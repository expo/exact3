use crate::{Analysis, Diagnostic, Result, hir as h};
use oxc_ast::ast::*;
use oxc_semantic::{Scoping, Semantic};
use oxc_span::GetSpan;
mod expressions;
type R<T> = Result<T>;
fn unsupported<T>(node: &impl GetSpan, what: &str) -> R<T> {
    Err(vec![Diagnostic::new(
        "s2.unsupported",
        format!("Cannot lower {what} in the register compiler"),
        node.span().into(),
    )])
}
fn at<T>(n: &impl GetSpan, kind: T) -> h::Node<T> {
    h::Node {
        span: n.span().into(),
        kind,
    }
}
fn id(n: &BindingIdentifier) -> usize {
    n.symbol_id.get().unwrap().index()
}
struct Lower<'s> {
    owner: usize,
    receiver: Option<usize>,
    arguments: Option<usize>,
    used_arguments: std::collections::BTreeSet<usize>,
    source: &'s str,
    superclass: Option<usize>,
    super_home: Option<usize>,
    derived_class: Option<usize>,
    new_target: Option<usize>,
    asynchronous: bool,
    used_new_target: std::collections::BTreeSet<usize>,
    checked_receivers: std::collections::BTreeSet<usize>,
    private_names: Vec<std::collections::BTreeMap<String, usize>>,
    class_bindings: Vec<(usize, usize)>,
    scopes: &'s Scoping,
    symbols: Vec<h::Symbol>,
    exports: Vec<(String, usize)>,
}
pub(super) fn module(p: &Program, s: &Semantic, analysis: Analysis) -> R<h::Module> {
    let scopes = s.scoping();
    let owner = |scope| {
        scopes
            .scope_ancestors(scope)
            .find(|&id| scopes.scope_flags(id).is_function())
            .unwrap_or(scopes.root_scope_id())
    };
    let symbols = scopes
        .symbol_ids()
        .map(|id| {
            let scope = scopes.symbol_scope_id(id);
            let home = owner(scope);
            h::Symbol {
                name: scopes.symbol_name(id).to_owned(),
                owner: home.index(),
                global: scope == scopes.root_scope_id(),
                captured: scopes
                    .get_resolved_references(id)
                    .any(|r| owner(r.scope_id()) != home),
                immutable: scopes.symbol_flags(id).is_const_variable(),
                lexical: scopes.symbol_flags(id).is_block_scoped(),
            }
        })
        .collect();
    let mut l = Lower {
        owner: scopes.root_scope_id().index(),
        receiver: None,
        arguments: None,
        used_arguments: Default::default(),
        source: p.source_text,
        superclass: None,
        super_home: None,
        derived_class: None,
        new_target: None,
        asynchronous: false,
        used_new_target: Default::default(),
        checked_receivers: Default::default(),
        private_names: Vec::new(),
        class_bindings: Vec::new(),
        scopes,
        symbols,
        exports: vec![],
    };
    let body = l.stmts(&p.body)?;
    Ok(h::Module {
        body,
        symbols: l.symbols,
        exports: l.exports,
        analysis,
    })
}
impl Lower<'_> {
    fn stmts(&mut self, ss: &[Statement]) -> R<Vec<h::Stmt>> {
        ss.iter().map(|s| self.stmt(s)).collect()
    }
    fn pattern(&mut self, p: &BindingPattern) -> R<h::Pattern> {
        use h::PatternKind::*;
        Ok(at(
            p,
            match p {
                BindingPattern::BindingIdentifier(i) => Id(id(i)),
                BindingPattern::ObjectPattern(o) => Object(
                    o.properties
                        .iter()
                        .map(|k| Ok((self.class_key(&k.key, k.computed)?, self.pattern(&k.value)?)))
                        .collect::<R<_>>()?,
                    o.rest
                        .as_ref()
                        .map(|rest| self.pattern(&rest.argument).map(Box::new))
                        .transpose()?,
                ),
                BindingPattern::ArrayPattern(a) => Array(
                    a.elements
                        .iter()
                        .map(|p| p.as_ref().map(|p| self.pattern(p)).transpose())
                        .collect::<R<_>>()?,
                    a.rest
                        .as_ref()
                        .map(|rest| self.pattern(&rest.argument).map(Box::new))
                        .transpose()?,
                ),
                BindingPattern::AssignmentPattern(a) => {
                    let pattern = self.pattern(&a.left)?;
                    self.default_pattern(pattern, &a.right)?
                }
            },
        ))
    }
    fn infer_initializer_name(&self, pattern: &h::Pattern, value: &mut h::Expr) {
        let name = match &pattern.kind {
            h::PatternKind::Id(id) => &self.symbols[*id].name,
            h::PatternKind::Reference(reference) => match &reference.kind {
                h::ExprKind::Local(id) => &self.symbols[*id].name,
                h::ExprKind::Global(name) => name,
                _ => return,
            },
            _ => return,
        };
        match &mut value.kind {
            h::ExprKind::Function(f) if f.display_name.is_empty() => {
                f.display_name.clone_from(name)
            }
            h::ExprKind::Class(class) if class.name.is_empty() => class.name.clone_from(name),
            _ => {}
        }
    }
    fn default_pattern(
        &mut self,
        pattern: h::Pattern,
        initializer: &Expression,
    ) -> R<h::PatternKind> {
        let mut value = self.expr(initializer)?;
        self.infer_initializer_name(&pattern, &mut value);
        Ok(h::PatternKind::Default(Box::new(pattern), value))
    }
    fn name(&self, k: &PropertyKey, computed: bool) -> R<String> {
        if !computed
            || matches!(
                k,
                PropertyKey::StringLiteral(_) | PropertyKey::NumericLiteral(_)
            )
        {
            if let Some(n) = k.static_name() {
                return Ok(n.into_owned());
            }
        }
        unsupported(k, "computed binding key")
    }
    fn vars(&mut self, v: &VariableDeclaration) -> R<h::StmtKind> {
        if v.declare {
            return Ok(h::StmtKind::Empty);
        }
        if !matches!(
            v.kind,
            VariableDeclarationKind::Var
                | VariableDeclarationKind::Let
                | VariableDeclarationKind::Const
        ) {
            return unsupported(v, "resource declarations");
        }
        Ok(h::StmtKind::Decl(
            v.declarations
                .iter()
                .map(|d| {
                    let pattern = self.pattern(&d.id)?;
                    let mut init = d.init.as_ref().map(|x| self.expr(x)).transpose()?;
                    if let Some(init) = &mut init {
                        self.infer_initializer_name(&pattern, init);
                    }
                    Ok((pattern, init))
                })
                .collect::<R<_>>()?,
            v.kind == VariableDeclarationKind::Var,
        ))
    }
    fn declaration(&mut self, d: &Declaration) -> R<h::StmtKind> {
        use h::{PatternKind, StmtKind};
        Ok(match d {
            Declaration::FunctionDeclaration(f) if f.body.is_some() => {
                StmtKind::Function(id(f.id.as_ref().unwrap()), self.function(f)?)
            }
            Declaration::VariableDeclaration(v) => self.vars(v)?,
            Declaration::ClassDeclaration(c) => StmtKind::Decl(
                vec![(
                    at(c.as_ref(), PatternKind::Id(id(c.id.as_ref().unwrap()))),
                    Some(at(c.as_ref(), self.class(c)?)),
                )],
                false,
            ),
            Declaration::TSTypeAliasDeclaration(_)
            | Declaration::TSInterfaceDeclaration(_)
            | Declaration::FunctionDeclaration(_) => StmtKind::Empty,
            _ => return unsupported(d, "declaration"),
        })
    }
    fn stmt(&mut self, s: &Statement) -> R<h::Stmt> {
        use Statement as A;
        use h::{ExprKind, PatternKind, StmtKind};
        let block = |l: &mut Self, x: &BlockStatement| l.stmts(&x.body);
        let kind = match s {
            A::ExportDeclaration(e) => {
                let lowered = self.declaration(&e.declaration)?;
                let mut ids = vec![];
                match &lowered {
                    StmtKind::Decl(ds, _) => {
                        for (p, _) in ds {
                            p.bindings(&mut ids)
                        }
                    }
                    StmtKind::Function(id, _) => ids.push(*id),
                    _ => {}
                }
                for i in ids {
                    self.exports.push((self.symbols[i].name.clone(), i));
                }
                lowered
            }
            A::ExportDefaultDeclaration(e) => {
                let (binding, expr, hoist) = match &e.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => (
                        f.id.as_ref().map(id),
                        at(f.as_ref(), ExprKind::Function(Box::new(self.function(f)?))),
                        true,
                    ),
                    ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                        (c.id.as_ref().map(id), at(c.as_ref(), self.class(c)?), false)
                    }
                    other => {
                        let Some(x) = other.as_expression() else {
                            return unsupported(s, "default export");
                        };
                        (None, self.expr(x)?, false)
                    }
                };
                let i = binding.unwrap_or_else(|| {
                    let i = self.symbols.len();
                    self.symbols.push(h::Symbol {
                        name: "default".into(),
                        owner: 0,
                        global: true,
                        captured: false,
                        immutable: true,
                        lexical: true,
                    });
                    i
                });
                self.exports.push(("default".into(), i));
                if hoist {
                    let ExprKind::Function(f) = expr.kind else {
                        unreachable!()
                    };
                    StmtKind::Function(i, *f)
                } else {
                    StmtKind::Decl(vec![(at(s, PatternKind::Id(i)), Some(expr))], false)
                }
            }
            A::ExportNamedDeclaration(e) => {
                for sp in &e.specifiers {
                    if e.export_kind.is_type() || sp.export_kind.is_type() {
                        continue;
                    }
                    let ExportSpecifier { local, .. } = sp;
                    let ModuleExportName::IdentifierReference(r) = local else {
                        return unsupported(s, "export name");
                    };
                    let Some(symbol) = self
                        .scopes
                        .get_reference(r.reference_id.get().unwrap())
                        .symbol_id()
                    else {
                        return unsupported(s, "unbound export");
                    };
                    self.exports
                        .push((sp.exported.name().to_string(), symbol.index()));
                }
                StmtKind::Empty
            }
            A::ImportDeclaration(i) if i.import_kind.is_type() => StmtKind::Empty,
            A::BlockStatement(b) => StmtKind::Block(block(self, b)?),
            A::EmptyStatement(_) => StmtKind::Empty,
            A::ExpressionStatement(e) => StmtKind::Expr(self.expr(&e.expression)?),
            A::ReturnStatement(r) => {
                StmtKind::Return(r.argument.as_ref().map(|x| self.expr(x)).transpose()?)
            }
            A::ThrowStatement(t) => StmtKind::Throw(self.expr(&t.argument)?),
            A::IfStatement(i) => StmtKind::If(
                self.expr(&i.test)?,
                Box::new(self.stmt(&i.consequent)?),
                i.alternate
                    .as_ref()
                    .map(|s| self.stmt(s).map(Box::new))
                    .transpose()?,
            ),
            A::WhileStatement(w) => StmtKind::Loop {
                init: None,
                test: Some(self.expr(&w.test)?),
                update: None,
                body: Box::new(self.stmt(&w.body)?),
                post: false,
            },
            A::DoWhileStatement(w) => StmtKind::Loop {
                init: None,
                test: Some(self.expr(&w.test)?),
                update: None,
                body: Box::new(self.stmt(&w.body)?),
                post: true,
            },
            A::ForStatement(f) => StmtKind::Loop {
                init: f
                    .init
                    .as_ref()
                    .map(|i| {
                        R::Ok(Box::new(at(
                            i,
                            match i {
                                ForStatementInit::VariableDeclaration(v) => self.vars(v)?,
                                x => StmtKind::Expr(self.expr(x.to_expression())?),
                            },
                        )))
                    })
                    .transpose()?,
                test: f.test.as_ref().map(|x| self.expr(x)).transpose()?,
                update: f.update.as_ref().map(|x| self.expr(x)).transpose()?,
                body: Box::new(self.stmt(&f.body)?),
                post: false,
            },
            A::ForInStatement(f) => {
                let target = match &f.left {
                    ForStatementLeft::VariableDeclaration(v) => h::ForInTarget::Binding(
                        self.pattern(&v.declarations[0].id)?,
                        v.kind != VariableDeclarationKind::Var,
                    ),
                    left => {
                        let target = left
                            .as_assignment_target()
                            .and_then(AssignmentTarget::as_simple_assignment_target);
                        let Some(target) = target else {
                            return unsupported(left, "destructuring assignment in for-in");
                        };
                        h::ForInTarget::Assignment(self.target(target)?)
                    }
                };
                StmtKind::ForIn(target, self.expr(&f.right)?, Box::new(self.stmt(&f.body)?))
            }
            A::ForOfStatement(f) if !f.r#await || self.asynchronous => {
                let (p, fresh) = match &f.left {
                    ForStatementLeft::VariableDeclaration(v) => (
                        self.pattern(&v.declarations[0].id)?,
                        v.kind != VariableDeclarationKind::Var,
                    ),
                    left => {
                        let Some(target) = left.as_assignment_target() else {
                            return unsupported(s, "loop target");
                        };
                        (self.assignment_pattern(target)?, false)
                    }
                };
                StmtKind::ForOf(
                    p,
                    self.expr(&f.right)?,
                    Box::new(self.stmt(&f.body)?),
                    fresh,
                    f.r#await,
                )
            }
            A::LabeledStatement(l) => {
                StmtKind::Label(l.label.name.to_string(), Box::new(self.stmt(&l.body)?))
            }
            A::BreakStatement(b) => StmtKind::Break(b.label.as_ref().map(|n| n.name.to_string())),
            A::ContinueStatement(c) => {
                StmtKind::Continue(c.label.as_ref().map(|n| n.name.to_string()))
            }
            A::SwitchStatement(sw) => StmtKind::Switch(
                self.expr(&sw.discriminant)?,
                sw.cases
                    .iter()
                    .map(|c| {
                        Ok((
                            c.test.as_ref().map(|x| self.expr(x)).transpose()?,
                            self.stmts(&c.consequent)?,
                        ))
                    })
                    .collect::<R<_>>()?,
            ),
            A::TryStatement(t) => StmtKind::Try(
                block(self, &t.block)?,
                t.handler
                    .as_ref()
                    .map(|c| {
                        R::Ok((
                            c.param
                                .as_ref()
                                .map(|p| self.pattern(&p.pattern))
                                .transpose()?,
                            block(self, &c.body)?,
                        ))
                    })
                    .transpose()?,
                t.finalizer.as_ref().map(|b| block(self, b)).transpose()?,
            ),
            s if s.is_declaration() => self.declaration(s.to_declaration())?,
            _ => return unsupported(s, "statement"),
        };
        Ok(at(s, kind))
    }
}
