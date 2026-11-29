use super::*;
use h::{ExprKind, Key};
fn string(s: &str, escaped: bool) -> Vec<u8> {
    if !escaped {
        return s.as_bytes().to_vec();
    }
    let mut chars = s.chars();
    let mut bytes = vec![];
    while let Some(c) = chars.next() {
        if c == '\u{fffd}' {
            let u = u16::from_str_radix(&chars.by_ref().take(4).collect::<String>(), 16)
                .expect("parser's escaped code unit");
            bytes.extend([
                0xe0 | (u >> 12) as u8,
                0x80 | ((u >> 6) & 63) as u8,
                0x80 | (u & 63) as u8,
            ]);
        } else {
            bytes.extend(c.encode_utf8(&mut [0; 4]).as_bytes());
        }
    }
    bytes
}
impl Lower<'_> {
    pub(super) fn reference(&mut self, r: &IdentifierReference) -> ExprKind {
        if let Some(id) = self
            .scopes
            .get_reference(r.reference_id.get().unwrap())
            .symbol_id()
        {
            let id = self.symbol_base + id.index();
            let binding = self
                .class_bindings
                .iter()
                .rev()
                .find_map(|&(outer, inner)| (outer == id).then_some(inner))
                .unwrap_or(id);
            return self.implicit(binding);
        }
        if r.name == "arguments" {
            if let Some(id) = self.arguments {
                self.used_arguments.insert(id);
                return self.implicit(id);
            }
        }
        ExprKind::Global(r.name.to_string())
    }
    fn hidden(&mut self, name: &str) -> usize {
        let i = self.symbol_base + self.symbols.len();
        self.symbols.push(h::Symbol {
            name: name.into(),
            owner: self.owner,
            global: false,
            captured: false,
            by_value: false,
            immutable: true,
            lexical: false,
        });
        i
    }
    fn implicit(&mut self, id: usize) -> ExprKind {
        let owner = self.owner;
        let symbol = self.symbol_mut(id);
        symbol.captured |= owner != symbol.owner;
        ExprKind::Local(id)
    }
    fn params(&mut self, p: &FormalParameters) -> R<(Vec<h::Pattern>, Option<h::Pattern>)> {
        let items: Vec<h::Pattern> = p
            .items
            .iter()
            .map(|i| {
                if i.accessibility.is_some() || i.readonly || i.r#override {
                    return unsupported(i, "TypeScript parameter properties");
                }
                if !i.decorators.is_empty() {
                    return unsupported(i, "parameter decorators");
                }
                let pat = self.pattern(&i.pattern)?;
                if let Some(v) = &i.initializer {
                    Ok(at(i, self.default_pattern(pat, v)?))
                } else {
                    Ok(pat)
                }
            })
            .collect::<R<_>>()?;
        let rest = p
            .rest
            .as_ref()
            .map(|r| self.pattern(&r.rest.argument))
            .transpose()?;
        let mut ids = vec![];
        for p in items.iter().chain(rest.iter()) {
            p.bindings(&mut ids)
        }
        for id in ids {
            self.symbol_mut(id).lexical = true;
        }
        Ok((items, rest))
    }
    pub(super) fn function(&mut self, f: &Function) -> R<h::Function> {
        self.function_with_receiver(f, false)
    }
    fn function_with_receiver(&mut self, f: &Function, derived: bool) -> R<h::Function> {
        let outer = (
            self.owner,
            self.receiver,
            self.arguments,
            self.new_target,
            self.asynchronous,
        );
        self.asynchronous = f.r#async;
        self.owner = self.scope_base + f.scope_id.get().unwrap().index();
        let receiver = self.hidden("this");
        // The receiver is written once, at entry, except in a derived
        // constructor, which binds it when `super` returns.
        self.symbol_mut(receiver).by_value = !derived;
        self.receiver = Some(receiver);
        if derived {
            self.checked_receivers.insert(receiver);
        }
        let new_target = self.hidden("new.target");
        self.new_target = Some(new_target);
        let arguments = self.symbol_base + self.symbols.len();
        self.arguments = Some(self.hidden("arguments"));
        let Some(function_body) = f.body.as_ref() else {
            return unsupported(f, "a function without a body");
        };
        let (params, rest) = self.params(&f.params)?;
        let body = self.stmts(&function_body.statements)?;
        (
            self.owner,
            self.receiver,
            self.arguments,
            self.new_target,
            self.asynchronous,
        ) = outer;
        self.checked_receivers.remove(&receiver);
        let new_target = if self.used_new_target.remove(&new_target) {
            Some(new_target)
        } else {
            self.symbol_mut(new_target).owner = usize::MAX;
            None
        };
        let arguments = if self.used_arguments.remove(&arguments) {
            Some(arguments)
        } else {
            self.symbol_mut(arguments).owner = usize::MAX;
            None
        };
        Ok(h::Function {
            scope: self.scope_base + f.scope_id.get().unwrap().index(),
            name: f.id.as_ref().map(|name| self.id(name)),
            receiver: Some(receiver),
            derived_constructor: derived,
            arguments,
            new_target,
            display_name: f
                .id
                .as_ref()
                .map_or_else(String::new, |id| id.name.to_string()),
            source: self.source[f.span.start as usize..f.span.end as usize].into(),
            constructable: !f.generator && !f.r#async,
            generator: f.generator,
            asynchronous: f.r#async,
            params,
            rest,
            body,
        })
    }
    pub(super) fn class(&mut self, c: &Class) -> R<ExprKind> {
        if !c.decorators.is_empty() {
            return unsupported(c, "class decorators");
        }
        let outer = (self.superclass, self.super_home, self.derived_class);
        let binding = c.id.as_ref().map(|name| {
            let local = self.hidden(name.name.as_str());
            self.symbol_mut(local).lexical = true;
            self.class_bindings.push((self.id(name), local));
            local
        });
        let heritage = if let Some(h) = &c.heritage {
            Some((self.hidden("super"), self.boxed(&h.expression)?))
        } else {
            None
        };
        let value = self.hidden("class");
        let prototype = self.hidden("class prototype");
        let mut scope = std::collections::BTreeMap::new();
        for element in &c.body.body {
            let key = match element {
                ClassElement::MethodDefinition(m) => &m.key,
                ClassElement::PropertyDefinition(f) => &f.key,
                _ => continue,
            };
            if let PropertyKey::PrivateIdentifier(name) = key {
                scope
                    .entry(name.name.to_string())
                    .or_insert_with(|| self.hidden(name.name.as_str()));
            }
        }
        let private_names = scope.iter().map(|(name, &id)| (name.clone(), id)).collect();
        self.private_names.push(scope);
        let name =
            c.id.as_ref()
                .map_or_else(String::new, |id| id.name.to_string());
        let mut constructor = None;
        let mut elements = Vec::new();
        let init_scope = usize::MAX - self.symbol_base - self.symbols.len() - 1;
        let mut init_receiver = None;
        let mut initializers = Vec::new();
        for element in &c.body.body {
            match element {
                // An overload signature or an abstract member is a type only.
                ClassElement::MethodDefinition(m) if m.value.body.is_none() => {}
                ClassElement::MethodDefinition(m) => {
                    if !m.decorators.is_empty() {
                        return unsupported(m.as_ref(), "method decorators");
                    }
                    let key = self.class_key(&m.key, m.computed)?;
                    let is_constructor = m.kind == MethodDefinitionKind::Constructor;
                    self.superclass = if is_constructor {
                        heritage.as_ref().map(|(id, _)| *id)
                    } else {
                        None
                    };
                    self.super_home = Some(if m.r#static { value } else { prototype });
                    self.derived_class = self.superclass.map(|_| value);
                    let mut function =
                        self.function_with_receiver(&m.value, self.derived_class.is_some())?;
                    function.source =
                        self.source[m.span.start as usize..m.span.end as usize].into();
                    function.constructable = is_constructor;
                    (self.superclass, self.super_home, self.derived_class) = outer;
                    if is_constructor {
                        constructor = Some(function);
                        continue;
                    }
                    let accessor = match m.kind {
                        MethodDefinitionKind::Get => Some(true),
                        MethodDefinitionKind::Set => Some(false),
                        _ => None,
                    };
                    elements.push(h::ClassElement::Method {
                        key,
                        accessor,
                        is_static: m.r#static,
                        function,
                    });
                }
                ClassElement::PropertyDefinition(f) => {
                    if !f.decorators.is_empty() {
                        return unsupported(f.as_ref(), "field decorators");
                    }
                    if f.declare {
                        continue;
                    }
                    let key = self.class_key(&f.key, f.computed)?;
                    let captured_key = if !f.r#static && matches!(key, Key::Computed(_)) {
                        Some(self.hidden("field key"))
                    } else {
                        None
                    };
                    let scope = (self.owner, self.receiver, self.new_target, self.super_home);
                    self.new_target = None;
                    self.super_home = Some(if f.r#static { value } else { prototype });
                    let static_value = if f.r#static {
                        self.receiver = Some(value);
                        Some(self.field_value(f)?)
                    } else {
                        self.owner = init_scope;
                        let receiver = *init_receiver.get_or_insert_with(|| self.hidden("this"));
                        self.receiver = Some(receiver);
                        let init_key = if let Some(id) = captured_key {
                            Key::Computed(Box::new(at(&f.key, self.implicit(id))))
                        } else {
                            if let Key::Private(id) = key {
                                self.implicit(id);
                            }
                            key.clone()
                        };
                        let init = self.field_value(f)?;
                        initializers.push(at(
                            f.as_ref(),
                            h::StmtKind::Expr(at(
                                f.as_ref(),
                                ExprKind::DefineField(
                                    Box::new(at(f.as_ref(), ExprKind::Local(receiver))),
                                    init_key,
                                    Box::new(init),
                                ),
                            )),
                        ));
                        None
                    };
                    (self.owner, self.receiver, self.new_target, self.super_home) = scope;
                    elements.push(h::ClassElement::Field {
                        key,
                        captured_key,
                        static_value,
                    });
                }
                ClassElement::StaticBlock(block) => {
                    let scope = (self.receiver, self.new_target, self.super_home);
                    (self.receiver, self.new_target, self.super_home) =
                        (Some(value), None, Some(value));
                    elements.push(h::ClassElement::Block(self.stmts(&block.body)?));
                    (self.receiver, self.new_target, self.super_home) = scope;
                }
                _ => return unsupported(element, "class element"),
            }
        }
        self.private_names.pop();
        if binding.is_some() {
            self.class_bindings.pop();
        }
        let initializer = init_receiver.map(|receiver| h::Function {
            scope: init_scope,
            name: None,
            receiver: Some(receiver),
            derived_constructor: false,
            arguments: None,
            new_target: None,
            display_name: String::new(),
            source: String::new(),
            constructable: false,
            generator: false,
            asynchronous: false,
            params: Vec::new(),
            rest: None,
            body: initializers,
        });
        Ok(ExprKind::Class(Box::new(h::Class {
            name,
            binding,
            prototype,
            value,
            heritage,
            private_names,
            constructor,
            initializer,
            elements,
        })))
    }
    fn field_value(&mut self, field: &PropertyDefinition) -> R<h::Expr> {
        let Some(x) = &field.value else {
            return Ok(at(field, ExprKind::Undefined));
        };
        let mut value = self.expr(x)?;
        // §15.7.10: an anonymous initializer is named by its field.
        let name = match &field.key {
            PropertyKey::PrivateIdentifier(name) => Some(format!("#{}", name.name)),
            _ if field.computed => None,
            key => Some(self.name(key, false)?),
        };
        if let Some(name) = name {
            name_anonymous(&mut value, &name);
        }
        Ok(value)
    }
    pub(super) fn class_key(&mut self, key: &PropertyKey, computed: bool) -> R<Key> {
        Ok(match key {
            PropertyKey::PrivateIdentifier(name) => Key::Private(self.private_name(name)?),
            _ if computed => Key::Computed(self.boxed(key.to_expression())?),
            _ => Key::Named(self.name(key, false)?),
        })
    }
    fn private_name(&mut self, name: &PrivateIdentifier) -> R<usize> {
        let Some(id) = self
            .private_names
            .iter()
            .rev()
            .find_map(|scope| scope.get(name.name.as_str()).copied())
        else {
            return unsupported(name, "undeclared private name");
        };
        self.implicit(id);
        Ok(id)
    }
    fn this_value(&mut self) -> ExprKind {
        let Some(id) = self.receiver else {
            return ExprKind::Undefined;
        };
        let reference = self.implicit(id);
        if self.checked_receivers.contains(&id) {
            ExprKind::CheckedThis(id)
        } else {
            reference
        }
    }
    fn super_member(&mut self, x: &Expression, key: Key) -> R<ExprKind> {
        let Some(home) = self.super_home else {
            return unsupported(x, "super without a class receiver");
        };
        Ok(ExprKind::SuperMember(
            Box::new(at(x, self.implicit(home))),
            Box::new(at(x, self.this_value())),
            key,
        ))
    }
    fn boxed(&mut self, x: &Expression) -> R<Box<h::Expr>> {
        self.expr(x).map(Box::new)
    }
    pub(super) fn target(&mut self, t: &SimpleAssignmentTarget) -> R<h::Expr> {
        Ok(at(
            t,
            match t {
                SimpleAssignmentTarget::AssignmentTargetIdentifier(i) => self.reference(i),
                SimpleAssignmentTarget::StaticMemberExpression(m) => ExprKind::Member(
                    self.boxed(&m.object)?,
                    Key::Named(m.property.name.to_string()),
                ),
                SimpleAssignmentTarget::ComputedMemberExpression(m) => ExprKind::Member(
                    self.boxed(&m.object)?,
                    Key::Computed(self.boxed(&m.expression)?),
                ),
                SimpleAssignmentTarget::PrivateFieldExpression(m) => ExprKind::Member(
                    self.boxed(&m.object)?,
                    Key::Private(self.private_name(&m.field)?),
                ),
                _ => return unsupported(t, "assignment target"),
            },
        ))
    }
    pub(super) fn assignment_pattern(&mut self, target: &AssignmentTarget) -> R<h::Pattern> {
        use h::PatternKind as P;
        let kind = match target {
            AssignmentTarget::ArrayAssignmentTarget(array) => P::Array(
                array
                    .elements
                    .iter()
                    .map(|item| {
                        item.as_ref()
                            .map(|item| self.assignment_default(item))
                            .transpose()
                    })
                    .collect::<R<_>>()?,
                array
                    .rest
                    .as_ref()
                    .map(|r| self.assignment_pattern(&r.target).map(Box::new))
                    .transpose()?,
            ),
            AssignmentTarget::ObjectAssignmentTarget(object) => P::Object(
                object
                    .properties
                    .iter()
                    .map(|property| match property {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(p) => {
                            let name = Key::Named(p.binding.name.to_string());
                            let reference = at(&p.binding, self.reference(&p.binding));
                            let reference = at(p.as_ref(), P::Reference(Box::new(reference)));
                            let value = match &p.init {
                                Some(init) => {
                                    at(p.as_ref(), self.default_pattern(reference, init)?)
                                }
                                None => reference,
                            };
                            Ok((name, value))
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(p) => Ok((
                            self.class_key(&p.name, p.computed)?,
                            self.assignment_default(&p.binding)?,
                        )),
                    })
                    .collect::<R<_>>()?,
                object
                    .rest
                    .as_ref()
                    .map(|r| self.assignment_pattern(&r.target).map(Box::new))
                    .transpose()?,
            ),
            _ => P::Reference(Box::new(self.target(target.to_simple_assignment_target())?)),
        };
        Ok(at(target, kind))
    }

    fn assignment_default(&mut self, target: &AssignmentTargetMaybeDefault) -> R<h::Pattern> {
        match target {
            AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(item) => {
                let pattern = self.assignment_pattern(&item.binding)?;
                Ok(at(
                    item.as_ref(),
                    self.default_pattern(pattern, &item.init)?,
                ))
            }
            _ => self.assignment_pattern(target.to_assignment_target()),
        }
    }

    fn args(&mut self, a: &[Argument]) -> R<Vec<h::Expr>> {
        a.iter()
            .map(|x| match x.as_expression() {
                Some(x) => self.expr(x),
                None => {
                    let Argument::SpreadElement(spread) = x else {
                        return unsupported(x, "argument");
                    };
                    Ok(at(x, ExprKind::Spread(self.boxed(&spread.argument)?)))
                }
            })
            .collect()
    }
    fn member(&mut self, object: &Expression, key: Key, optional: bool) -> R<ExprKind> {
        if matches!(object, Expression::Super(_)) {
            return self.super_member(object, key);
        }
        let object = self.boxed(object)?;
        Ok(if optional {
            ExprKind::OptionalMember(object, key)
        } else {
            ExprKind::Member(object, key)
        })
    }

    fn call_expression(&mut self, call: &CallExpression) -> R<ExprKind> {
        let callee = self.boxed(&call.callee)?;
        let args = self.args(&call.arguments)?;
        Ok(if call.optional {
            ExprKind::OptionalCall(callee, args)
        } else {
            ExprKind::Call(callee, args, false)
        })
    }

    fn chain(&mut self, chain: &ChainExpression) -> R<ExprKind> {
        let kind = match &chain.expression {
            ChainElement::CallExpression(call) => self.call_expression(call)?,
            ChainElement::StaticMemberExpression(member) => self.member(
                &member.object,
                Key::Named(member.property.name.to_string()),
                member.optional,
            )?,
            ChainElement::ComputedMemberExpression(member) => {
                let key = Key::Computed(self.boxed(&member.expression)?);
                self.member(&member.object, key, member.optional)?
            }
            ChainElement::PrivateFieldExpression(member) => {
                let key = Key::Private(self.private_name(&member.field)?);
                self.member(&member.object, key, member.optional)?
            }
            ChainElement::TSNonNullExpression(member) => self.expr(&member.expression)?.kind,
        };
        Ok(ExprKind::Chain(Box::new(at(&chain.expression, kind))))
    }

    pub(super) fn expr(&mut self, x: &Expression) -> R<h::Expr> {
        use Expression as A;
        let kind = match x.get_inner_expression() {
            A::Identifier(i) => self.reference(i),
            A::ThisExpression(_) => self.this_value(),
            A::NewTarget(_) => {
                if let Some(id) = self.new_target {
                    self.used_new_target.insert(id);
                    self.implicit(id)
                } else {
                    ExprKind::Undefined
                }
            }
            A::Super(_) => return unsupported(x, "standalone super"),
            A::BigIntLiteral(n) => ExprKind::BigInt(decimal_to_hex(n.value.as_str())),
            A::RegExpLiteral(r) => ExprKind::RegExp(
                r.regex.pattern.text.as_bytes().into(),
                r.regex.flags.to_string().into_bytes(),
            ),
            A::NumericLiteral(n) => ExprKind::Number(n.value),
            A::StringLiteral(s) => ExprKind::String(string(s.value.as_str(), s.lone_surrogates)),
            A::BooleanLiteral(b) => ExprKind::Bool(b.value),
            A::NullLiteral(_) => ExprKind::Null,
            A::ArrayExpression(a) => ExprKind::Array(
                a.elements
                    .iter()
                    .map(|e| match e.as_expression() {
                        Some(x) => self.expr(x).map(Some),
                        None if matches!(e, ArrayExpressionElement::Elision(_)) => Ok(None),
                        None => {
                            let ArrayExpressionElement::SpreadElement(spread) = e else {
                                return unsupported(e, "array element");
                            };
                            Ok(Some(at(e, ExprKind::Spread(self.boxed(&spread.argument)?))))
                        }
                    })
                    .collect::<R<_>>()?,
            ),
            A::ObjectExpression(o) => {
                let mut fields = vec![];
                for p in &o.properties {
                    let p = match p {
                        ObjectPropertyKind::ObjectProperty(p) => p,
                        ObjectPropertyKind::SpreadProperty(spread) => {
                            fields.push(h::ObjectEntry::Spread(self.expr(&spread.argument)?));
                            continue;
                        }
                    };
                    // The colon form of `__proto__`, neither computed, shorthand
                    // nor a method, sets the prototype instead of a property.
                    if !p.computed
                        && !p.shorthand
                        && !p.method
                        && p.kind == PropertyKind::Init
                        && self.name(&p.key, false)? == "__proto__"
                    {
                        fields.push(h::ObjectEntry::Prototype(self.expr(&p.value)?));
                        continue;
                    }
                    let accessor = match p.kind {
                        PropertyKind::Init => None,
                        PropertyKind::Get => Some(true),
                        PropertyKind::Set => Some(false),
                    };
                    let key = if p.computed {
                        Key::Computed(self.boxed(p.key.to_expression())?)
                    } else {
                        Key::Named(self.name(&p.key, false)?)
                    };
                    // A method of a literal has the literal as its home object,
                    // never an enclosing class's (ECMA-262 §15.4.4).
                    let home = if p.method || accessor.is_some() {
                        self.super_home.take()
                    } else {
                        self.super_home
                    };
                    let value = self.expr(&p.value);
                    self.super_home = home;
                    let mut value = value?;
                    if let (Key::Named(name), None) = (&key, accessor) {
                        if matches!(value.kind, ExprKind::Class(_)) {
                            name_anonymous(&mut value, name);
                        }
                    }
                    if let ExprKind::Function(f) = &mut value.kind {
                        if f.display_name.is_empty() {
                            if let Key::Named(name) = &key {
                                f.display_name = match accessor {
                                    Some(true) => format!("get {name}"),
                                    Some(false) => format!("set {name}"),
                                    None => name.clone(),
                                };
                            }
                        }
                        if p.method || accessor.is_some() {
                            f.constructable = false;
                            f.source =
                                self.source[p.span.start as usize..p.span.end as usize].into();
                        }
                    }
                    fields.push(h::ObjectEntry::Property(key, value, accessor));
                }
                ExprKind::Object(fields)
            }
            A::TaggedTemplateExpression(t) => {
                let tag = self.boxed(&t.tag)?;
                let strings = t
                    .quasi
                    .quasis
                    .iter()
                    .map(|q| h::TemplatePart {
                        raw: q.value.raw.as_bytes().to_vec(),
                        cooked: q
                            .value
                            .cooked
                            .as_ref()
                            .map(|value| string(value.as_str(), q.lone_surrogates)),
                    })
                    .collect();
                let values = t
                    .quasi
                    .expressions
                    .iter()
                    .map(|v| self.expr(v))
                    .collect::<R<_>>()?;
                ExprKind::TaggedTemplate(tag, strings, values)
            }
            A::TemplateLiteral(t) => {
                let mut parts = vec![];
                for (i, q) in t.quasis.iter().enumerate() {
                    parts.push(at(
                        q,
                        ExprKind::String(string(
                            q.value.cooked.unwrap().as_str(),
                            q.lone_surrogates,
                        )),
                    ));
                    if let Some(x) = t.expressions.get(i) {
                        parts.push(self.expr(x)?);
                    }
                }
                ExprKind::Template(parts)
            }
            A::FunctionExpression(f) => ExprKind::Function(Box::new(self.function(f)?)),
            A::ClassExpression(c) => self.class(c)?,
            A::ArrowFunctionExpression(f) => {
                let outer = (self.owner, self.asynchronous);
                self.owner = self.scope_base + f.scope_id.get().unwrap().index();
                self.asynchronous = f.r#async;
                let (params, rest) = self.params(&f.params)?;
                let body = match &f.body {
                    ArrowFunctionBody::FunctionBody(b) => self.stmts(&b.statements)?,
                    e => vec![at(
                        e,
                        h::StmtKind::Return(Some(self.expr(e.to_expression())?)),
                    )],
                };
                (self.owner, self.asynchronous) = outer;
                ExprKind::Function(Box::new(h::Function {
                    scope: self.scope_base + f.scope_id.get().unwrap().index(),
                    name: None,
                    receiver: None,
                    derived_constructor: false,
                    arguments: None,
                    new_target: None,
                    display_name: String::new(),
                    source: self.source[f.span.start as usize..f.span.end as usize].into(),
                    constructable: false,
                    generator: false,
                    asynchronous: f.r#async,
                    params,
                    rest,
                    body,
                }))
            }
            A::UnaryExpression(u) => {
                ExprKind::Unary(u.operator.as_str().into(), self.boxed(&u.argument)?)
            }
            A::AwaitExpression(a) if self.await_allowed() => {
                ExprKind::Await(self.boxed(&a.argument)?)
            }
            A::ImportMeta(_) if self.links.is_some() => ExprKind::Local(self.import_meta()),
            A::ImportExpression(i) if self.links.is_some() && i.phase.is_none() => {
                let A::StringLiteral(source) = i.source.get_inner_expression() else {
                    return unsupported(i.as_ref(), "dynamic import specifier");
                };
                ExprKind::DynamicImport {
                    root: self.scope_base,
                    request: self.request(source, RequestKind::Dynamic, false),
                    options: i
                        .options
                        .as_ref()
                        .map(|value| self.boxed(value))
                        .transpose()?,
                }
            }
            A::YieldExpression(y) => ExprKind::Yield(
                y.argument
                    .as_ref()
                    .map(|argument| self.boxed(argument))
                    .transpose()?,
                y.delegate,
            ),
            A::UpdateExpression(u) => ExprKind::Update(
                u.operator.as_str().into(),
                Box::new(self.target(&u.argument)?),
                u.prefix,
            ),
            A::BinaryExpression(b) => ExprKind::Binary(
                b.operator.as_str().into(),
                self.boxed(&b.left)?,
                self.boxed(&b.right)?,
            ),
            A::LogicalExpression(b) => ExprKind::Binary(
                b.operator.as_str().into(),
                self.boxed(&b.left)?,
                self.boxed(&b.right)?,
            ),
            A::AssignmentExpression(a) => {
                if let Some(target) = a.left.as_simple_assignment_target() {
                    let target = self.target(target)?;
                    let mut value = self.expr(&a.right)?;
                    // `=`, `&&=`, `||=` and `??=` to an identifier name an
                    // anonymous function or class.
                    // A parenthesized target is not an IdentifierRef (§13.15.2).
                    let end = a.left.span().end as usize;
                    let covered = self.source[end..].trim_start().starts_with(')');
                    if !covered && matches!(a.operator.as_str(), "=" | "&&=" | "||=" | "??=") {
                        let name = match &target.kind {
                            ExprKind::Local(id) => Some(self.symbol(*id).name.clone()),
                            ExprKind::Global(name) => Some(name.clone()),
                            _ => None,
                        };
                        if let Some(name) = name {
                            name_anonymous(&mut value, &name);
                        }
                    }
                    ExprKind::Assign(
                        a.operator.as_str().into(),
                        Box::new(target),
                        Box::new(value),
                    )
                } else {
                    ExprKind::Destructure(
                        Box::new(self.assignment_pattern(&a.left)?),
                        self.boxed(&a.right)?,
                    )
                }
            }
            A::ConditionalExpression(c) => ExprKind::Conditional(
                self.boxed(&c.test)?,
                self.boxed(&c.consequent)?,
                self.boxed(&c.alternate)?,
            ),
            A::SequenceExpression(s) => ExprKind::Sequence(
                s.expressions
                    .iter()
                    .map(|e| self.expr(e))
                    .collect::<R<_>>()?,
            ),
            A::ChainExpression(chain) => self.chain(chain)?,
            A::StaticMemberExpression(m) => self.member(
                &m.object,
                Key::Named(m.property.name.to_string()),
                m.optional,
            )?,
            A::ComputedMemberExpression(m) => {
                let key = Key::Computed(self.boxed(&m.expression)?);
                self.member(&m.object, key, m.optional)?
            }
            A::PrivateFieldExpression(m) => {
                let key = Key::Private(self.private_name(&m.field)?);
                self.member(&m.object, key, m.optional)?
            }
            A::PrivateInExpression(m) => {
                ExprKind::PrivateIn(self.private_name(&m.left)?, self.boxed(&m.right)?)
            }
            A::CallExpression(c) if matches!(c.callee, A::Super(_)) => {
                let parent = self.superclass.ok_or_else(|| {
                    vec![Diagnostic::new(
                        "s2.super",
                        "Missing base class",
                        x.span().into(),
                    )]
                })?;
                let receiver = self.receiver.unwrap();
                let new_target = self.new_target.unwrap();
                let class = self.derived_class.unwrap();
                for id in [parent, receiver, new_target, class] {
                    self.implicit(id);
                }
                self.used_new_target.insert(new_target);
                ExprKind::SuperCall {
                    parent,
                    receiver,
                    new_target,
                    class,
                    args: self.args(&c.arguments)?,
                }
            }
            A::CallExpression(c) => self.call_expression(c)?,
            A::NewExpression(c) => {
                ExprKind::Call(self.boxed(&c.callee)?, self.args(&c.arguments)?, true)
            }
            _ => return unsupported(x, "expression"),
        };
        Ok(at(x, kind))
    }
}

/// The lowercase hexadecimal digits of a decimal literal's magnitude, so a
/// BigInt literal is converted once, when it is compiled.
fn decimal_to_hex(decimal: &str) -> Vec<u8> {
    // Limbs of 32 bits, least significant first.
    let mut limbs: Vec<u32> = Vec::new();
    for chunk in decimal.as_bytes().chunks(9) {
        let mut scale = 1u64;
        let mut carry = 0u64;
        for &digit in chunk {
            scale *= 10;
            carry = carry * 10 + u64::from(digit.wrapping_sub(b'0') % 10);
        }
        for limb in &mut limbs {
            let next = u64::from(*limb) * scale + carry;
            *limb = next as u32;
            carry = next >> 32;
        }
        if carry != 0 {
            limbs.push(carry as u32);
        }
    }
    while limbs.last() == Some(&0) {
        limbs.pop();
    }
    let Some((top, rest)) = limbs.split_last() else {
        return b"0".to_vec();
    };
    let mut hex = format!("{top:x}");
    for limb in rest.iter().rev() {
        hex.push_str(&format!("{limb:08x}"));
    }
    hex.into_bytes()
}

#[cfg(test)]
mod bigint_literal_tests {
    use super::decimal_to_hex;

    #[test]
    fn decimal_literals_become_hexadecimal_magnitudes() {
        for (decimal, hex) in [
            ("0", "0"),
            ("000", "0"),
            ("255", "ff"),
            ("4294967296", "100000000"),
            ("18446744073709551615", "ffffffffffffffff"),
            ("1000000000000000000000", "3635c9adc5dea00000"),
        ] {
            assert_eq!(decimal_to_hex(decimal), hex.as_bytes(), "{decimal}");
        }
    }
}
