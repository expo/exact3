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
            return ExprKind::Local(id.index());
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
        let i = self.symbols.len();
        self.symbols.push(h::Symbol {
            name: name.into(),
            owner: self.owner,
            global: false,
            captured: false,
            immutable: true,
            lexical: false,
        });
        i
    }
    fn implicit(&mut self, id: usize) -> ExprKind {
        self.symbols[id].captured |= self.owner != self.symbols[id].owner;
        ExprKind::Local(id)
    }
    fn params(&mut self, p: &FormalParameters) -> R<(Vec<h::Pattern>, Option<h::Pattern>)> {
        let items: Vec<h::Pattern> = p
            .items
            .iter()
            .map(|i| {
                let pat = self.pattern(&i.pattern)?;
                if let Some(v) = &i.initializer {
                    Ok(at(i, h::PatternKind::Default(Box::new(pat), self.expr(v)?)))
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
            self.symbols[id].lexical = true;
        }
        Ok((items, rest))
    }
    pub(super) fn function(&mut self, f: &Function) -> R<h::Function> {
        if f.r#async || f.generator {
            return unsupported(f, "async or generator body");
        }
        let outer = (self.owner, self.receiver, self.arguments);
        self.owner = f.scope_id.get().unwrap().index();
        let receiver = self.hidden("this");
        self.receiver = Some(receiver);
        let arguments = self.symbols.len();
        self.arguments = Some(self.hidden("arguments"));
        let (params, rest) = self.params(&f.params)?;
        let body = self.stmts(&f.body.as_ref().unwrap().statements)?;
        (self.owner, self.receiver, self.arguments) = outer;
        let arguments = if self.used_arguments.remove(&arguments) {
            Some(arguments)
        } else {
            self.symbols[arguments].owner = usize::MAX;
            None
        };
        Ok(h::Function {
            scope: f.scope_id.get().unwrap().index(),
            name: f.id.as_ref().map(id),
            receiver: Some(receiver),
            arguments,
            display_name: f
                .id
                .as_ref()
                .map_or_else(String::new, |id| id.name.to_string()),
            source: self.source[f.span.start as usize..f.span.end as usize].into(),
            constructable: true,
            params,
            rest,
            body,
        })
    }
    pub(super) fn class(&mut self, c: &Class) -> R<ExprKind> {
        let outer = self.superclass;
        let heritage = if let Some(h) = &c.heritage {
            Some((self.hidden("super"), self.boxed(&h.expression)?))
        } else {
            None
        };
        self.superclass = heritage.as_ref().map(|(id, _)| *id);
        let mut methods = vec![];
        for el in &c.body.body {
            let ClassElement::MethodDefinition(m) = el else {
                return unsupported(el, "class field");
            };
            if m.r#static || !m.decorators.is_empty() {
                return unsupported(el, "static or decorated method");
            }
            let name = self.name(&m.key, m.computed)?;
            let mut function = self.function(&m.value)?;
            function.display_name = match m.kind {
                MethodDefinitionKind::Get => format!("get {name}"),
                MethodDefinitionKind::Set => format!("set {name}"),
                _ => name.clone(),
            };
            function.source = self.source[m.span.start as usize..m.span.end as usize].into();
            function.constructable = m.kind == MethodDefinitionKind::Constructor;
            methods.push(h::Method {
                name,
                kind: match m.kind {
                    MethodDefinitionKind::Constructor => "constructor",
                    MethodDefinitionKind::Method => "method",
                    MethodDefinitionKind::Get => "get",
                    MethodDefinitionKind::Set => "set",
                }
                .into(),
                function,
            });
        }
        self.superclass = outer;
        Ok(ExprKind::Class(methods, heritage))
    }
    fn super_member(&mut self, x: &Expression, key: Key) -> R<ExprKind> {
        let (Some(base), Some(receiver)) = (self.superclass, self.receiver) else {
            return unsupported(x, "super without a class receiver");
        };
        Ok(ExprKind::SuperMember(
            Box::new(at(x, self.implicit(base))),
            Box::new(at(x, self.implicit(receiver))),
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
                _ => return unsupported(t, "assignment target"),
            },
        ))
    }
    fn args(&mut self, a: &[Argument]) -> R<Vec<h::Expr>> {
        a.iter()
            .map(|x| match x.as_expression() {
                Some(x) => self.expr(x),
                None => unsupported(x, "spread argument"),
            })
            .collect()
    }
    pub(super) fn expr(&mut self, x: &Expression) -> R<h::Expr> {
        use Expression as A;
        let kind = match x.get_inner_expression() {
            A::Identifier(i) => self.reference(i),
            A::ThisExpression(_) => self
                .receiver
                .map_or(ExprKind::Undefined, |i| self.implicit(i)),
            A::Super(_) => return unsupported(x, "standalone super"),
            A::BigIntLiteral(n) => ExprKind::Call(
                Box::new(at(x, ExprKind::Global("BigInt".into()))),
                vec![at(x, ExprKind::String(n.value.as_bytes().into()))],
                false,
            ),
            A::RegExpLiteral(r) => ExprKind::Call(
                Box::new(at(x, ExprKind::Global("RegExp".into()))),
                vec![
                    at(x, ExprKind::String(r.regex.pattern.text.as_bytes().into())),
                    at(x, ExprKind::String(r.regex.flags.to_string().into_bytes())),
                ],
                true,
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
                        None => unsupported(e, "array spread"),
                    })
                    .collect::<R<_>>()?,
            ),
            A::ObjectExpression(o) => {
                let mut fields = vec![];
                for p in &o.properties {
                    let ObjectPropertyKind::ObjectProperty(p) = p else {
                        return unsupported(p, "object spread");
                    };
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
                    let mut value = self.expr(&p.value)?;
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
                    fields.push((key, value, accessor));
                }
                ExprKind::Object(fields)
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
                if f.r#async {
                    return unsupported(x, "async arrow");
                }
                let outer = self.owner;
                self.owner = f.scope_id.get().unwrap().index();
                let (params, rest) = self.params(&f.params)?;
                let body = match &f.body {
                    ArrowFunctionBody::FunctionBody(b) => self.stmts(&b.statements)?,
                    e => vec![at(
                        e,
                        h::StmtKind::Return(Some(self.expr(e.to_expression())?)),
                    )],
                };
                self.owner = outer;
                ExprKind::Function(Box::new(h::Function {
                    scope: f.scope_id.get().unwrap().index(),
                    name: None,
                    receiver: None,
                    arguments: None,
                    display_name: String::new(),
                    source: self.source[f.span.start as usize..f.span.end as usize].into(),
                    constructable: false,
                    params,
                    rest,
                    body,
                }))
            }
            A::UnaryExpression(u) => {
                ExprKind::Unary(u.operator.as_str().into(), self.boxed(&u.argument)?)
            }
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
                let Some(t) = a.left.as_simple_assignment_target() else {
                    return unsupported(x, "destructuring assignment");
                };
                ExprKind::Assign(
                    a.operator.as_str().into(),
                    Box::new(self.target(t)?),
                    self.boxed(&a.right)?,
                )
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
            A::StaticMemberExpression(m) if matches!(m.object, A::Super(_)) => {
                self.super_member(x, Key::Named(m.property.name.to_string()))?
            }
            A::ComputedMemberExpression(m) if matches!(m.object, A::Super(_)) => {
                let key = Key::Computed(self.boxed(&m.expression)?);
                self.super_member(x, key)?
            }
            A::StaticMemberExpression(m) => ExprKind::Member(
                self.boxed(&m.object)?,
                Key::Named(m.property.name.to_string()),
            ),
            A::ComputedMemberExpression(m) => ExprKind::Member(
                self.boxed(&m.object)?,
                Key::Computed(self.boxed(&m.expression)?),
            ),
            A::CallExpression(c) if matches!(c.callee, A::Super(_)) => {
                let parent = self.superclass.ok_or_else(|| {
                    vec![Diagnostic::new(
                        "s2.super",
                        "Missing base class",
                        x.span().into(),
                    )]
                })?;
                let receiver = self.receiver.unwrap();
                ExprKind::SuperCall(
                    Box::new(at(x, self.implicit(parent))),
                    Box::new(at(x, self.implicit(receiver))),
                    self.args(&c.arguments)?,
                )
            }
            A::CallExpression(c) => {
                ExprKind::Call(self.boxed(&c.callee)?, self.args(&c.arguments)?, false)
            }
            A::NewExpression(c) => {
                ExprKind::Call(self.boxed(&c.callee)?, self.args(&c.arguments)?, true)
            }
            _ => return unsupported(x, "expression"),
        };
        Ok(at(x, kind))
    }
}
