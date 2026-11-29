use crate::modules::{Import, ModuleLinks, Request, RequestKind};
use crate::{hir as h, Analysis, Diagnostic, Result};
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
fn has_attributes(clause: Option<&WithClause<'_>>) -> bool {
    clause.is_some_and(|clause| !clause.with_entries.is_empty())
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
    symbol_base: usize,
    scope_base: usize,
    links: Option<ModuleLinks>,
}
/// Whether closures may hold `id` by value (`hir::Symbol::by_value`).
///
/// The binding is a `let`, a `const` or a parameter that no reference
/// assigns. For each reference from another function, the closure its home
/// function makes is the outermost function or class around the reference:
/// an expression is made where it stands, and a function declaration at the
/// start of the block that holds it. That point must follow the end of the
/// binding's declaration in the text. Inside one instance of the binding's
/// block control only moves forward, so a closure made after the declaration
/// in the text is made after the declaration ran, or in a run that skipped
/// the declaration for good (a `switch` case), where the closure holds the
/// uninitialised marker and a read throws as the cell's would.
fn held_by_value(
    s: &Semantic,
    id: oxc_semantic::SymbolId,
    home: oxc_semantic::ScopeId,
    owner: &impl Fn(oxc_semantic::ScopeId) -> oxc_semantic::ScopeId,
) -> bool {
    use oxc_ast::AstKind;
    let scopes = s.scoping();
    let nodes = s.nodes();
    let declared = match nodes.kind(scopes.symbol_declaration(id)) {
        AstKind::VariableDeclarator(d) if scopes.symbol_flags(id).is_block_scoped() => d.span.end,
        AstKind::FormalParameter(p) => p.span.end,
        _ => return false,
    };
    let home_node = scopes.get_node_id(home);
    let mut captured = false;
    for r in scopes.get_resolved_references(id) {
        if r.is_write() {
            return false;
        }
        if owner(r.scope_id()) == home {
            continue;
        }
        captured = true;
        // The outermost closure-making node between the reference and the home function.
        let mut made = None;
        for node in nodes.ancestor_ids(r.node_id()) {
            if node == home_node {
                break;
            }
            match nodes.kind(node) {
                AstKind::ArrowFunctionExpression(f) => made = Some(f.span.start),
                AstKind::Class(c) => made = Some(c.span.start),
                AstKind::Function(f) if f.is_declaration() => {
                    made = match nodes.parent_kind(node) {
                        AstKind::BlockStatement(b) => Some(b.span.start),
                        AstKind::FunctionBody(b) => Some(b.span.start),
                        _ => return false,
                    }
                }
                AstKind::Function(f) => made = Some(f.span.start),
                _ => {}
            }
        }
        if made.is_none_or(|at| at < declared) {
            return false;
        }
    }
    captured
}
pub(super) fn module(p: &Program, s: &Semantic, analysis: Analysis) -> R<h::Module> {
    chunk(p, s, analysis, 0, 0, None).map(|(module, _)| module)
}

pub(super) fn chunk(
    p: &Program,
    s: &Semantic,
    analysis: Analysis,
    symbol_base: usize,
    scope_base: usize,
    links: Option<ModuleLinks>,
) -> R<(h::Module, Option<ModuleLinks>)> {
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
            let global = scope == scopes.root_scope_id();
            h::Symbol {
                name: scopes.symbol_name(id).to_owned(),
                owner: home.index() + scope_base,
                global,
                captured: scopes
                    .get_resolved_references(id)
                    .any(|r| owner(r.scope_id()) != home),
                by_value: !global && held_by_value(s, id, home, &owner),
                immutable: scopes.symbol_flags(id).is_const_variable(),
                lexical: scopes.symbol_flags(id).is_block_scoped(),
            }
        })
        .collect();
    let mut l = Lower {
        owner: scopes.root_scope_id().index() + scope_base,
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
        symbol_base,
        scope_base,
        links,
    };
    let body = l.stmts(&p.body)?;
    Ok((
        h::Module {
            body,
            symbols: l.symbols,
            exports: l.exports,
            analysis,
        },
        l.links,
    ))
}
impl Lower<'_> {
    fn id(&self, n: &BindingIdentifier) -> usize {
        n.symbol_id.get().unwrap().index() + self.symbol_base
    }
    fn symbol(&self, id: usize) -> &h::Symbol {
        &self.symbols[id - self.symbol_base]
    }
    fn symbol_mut(&mut self, id: usize) -> &mut h::Symbol {
        &mut self.symbols[id - self.symbol_base]
    }
    fn await_allowed(&mut self) -> bool {
        if self.owner == self.scope_base {
            if let Some(links) = &mut self.links {
                links.asynchronous = true;
                return true;
            }
        }
        self.asynchronous
    }
    fn import_meta(&mut self) -> usize {
        let links = self.links.as_mut().unwrap();
        *links.metadata.get_or_insert_with(|| {
            let id = self.symbol_base + self.symbols.len();
            self.symbols.push(h::Symbol {
                name: String::new(),
                owner: self.scope_base,
                global: true,
                captured: false,
                by_value: false,
                immutable: true,
                lexical: false,
            });
            id
        })
    }
    fn request(&mut self, source: &StringLiteral, kind: RequestKind, attributes: bool) -> usize {
        let links = self.links.as_mut().unwrap();
        let id = links.requests.len();
        links.requests.push(Request {
            specifier: source.value.to_string(),
            kind,
            span: source.span.into(),
            attributes,
        });
        id
    }
    fn add_import(&mut self, binding: usize, name: Option<String>, request: usize, span: h::Span) {
        let symbol = self.symbol_mut(binding);
        symbol.immutable = true;
        symbol.lexical = true;
        self.links.as_mut().unwrap().imports.push(Import {
            binding,
            name,
            request,
            span,
        });
    }
    fn import_declaration(&mut self, declaration: &ImportDeclaration) {
        let request = self.request(
            &declaration.source,
            RequestKind::Static,
            has_attributes(declaration.with_clause.as_deref()),
        );
        for spec in declaration.specifiers.iter().flatten() {
            use ImportDeclarationSpecifier as I;
            let (local, name) = match spec {
                I::ImportSpecifier(spec) if spec.import_kind.is_type() => continue,
                I::ImportSpecifier(spec) => {
                    let ImportSpecifier {
                        local, imported, ..
                    } = &**spec;
                    (local, Some(imported.name().to_string()))
                }
                I::ImportDefaultSpecifier(spec) => {
                    let ImportDefaultSpecifier { local, .. } = &**spec;
                    (local, Some("default".into()))
                }
                I::ImportNamespaceSpecifier(spec) => {
                    let ImportNamespaceSpecifier { local, .. } = &**spec;
                    (local, None)
                }
            };
            self.add_import(self.id(local), name, request, spec.span().into());
        }
    }
    fn export_from(&mut self, declaration: &ExportFromDeclaration) {
        if declaration.export_kind.is_type() {
            return;
        }
        let request = self.request(
            &declaration.source,
            RequestKind::Static,
            has_attributes(declaration.with_clause.as_deref()),
        );
        for spec in &declaration.specifiers {
            if !spec.export_kind.is_type() {
                self.reexport(
                    spec.exported.name().to_string(),
                    Some(spec.local.name().to_string()),
                    request,
                    spec.span.into(),
                );
            }
        }
    }
    fn export_all(&mut self, declaration: &ExportAllDeclaration) {
        if declaration.export_kind.is_type() {
            return;
        }
        let request = self.request(
            &declaration.source,
            RequestKind::Static,
            has_attributes(declaration.with_clause.as_deref()),
        );
        if let Some(exported) = &declaration.exported {
            self.reexport(
                exported.name().to_string(),
                None,
                request,
                exported.span().into(),
            );
        } else {
            self.links.as_mut().unwrap().stars.push(request);
        }
    }
    fn reexport(&mut self, label: String, name: Option<String>, request: usize, span: h::Span) {
        let local = self.symbol_base + self.symbols.len();
        self.symbols.push(h::Symbol {
            name: label.clone(),
            owner: self.scope_base,
            global: true,
            captured: false,
            by_value: false,
            immutable: true,
            lexical: true,
        });
        self.add_import(local, name, request, span);
        self.exports.push((label, local));
    }
    fn stmts(&mut self, ss: &[Statement]) -> R<Vec<h::Stmt>> {
        ss.iter().map(|s| self.stmt(s)).collect()
    }
    fn pattern(&mut self, p: &BindingPattern) -> R<h::Pattern> {
        use h::PatternKind::*;
        Ok(at(
            p,
            match p {
                BindingPattern::BindingIdentifier(i) => Id(self.id(i)),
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
            h::PatternKind::Id(id) => &self.symbol(*id).name,
            h::PatternKind::Reference(reference) => match &reference.kind {
                h::ExprKind::Local(id) => &self.symbol(*id).name,
                h::ExprKind::Global(name) => name,
                _ => return,
            },
            _ => return,
        };
        name_anonymous(value, name);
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
                StmtKind::Function(self.id(f.id.as_ref().unwrap()), self.function(f)?)
            }
            Declaration::VariableDeclaration(v) => self.vars(v)?,
            // `declare class` states a type and makes no value.
            Declaration::ClassDeclaration(c) if c.declare => StmtKind::Empty,
            Declaration::ClassDeclaration(c) => StmtKind::Decl(
                vec![(
                    at(c.as_ref(), PatternKind::Id(self.id(c.id.as_ref().unwrap()))),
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
        use h::{ExprKind, PatternKind, StmtKind};
        use Statement as A;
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
                    self.exports.push((self.symbol(i).name.clone(), i));
                }
                lowered
            }
            A::ExportDefaultDeclaration(e) => {
                let (binding, expr, hoist) = match &e.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => (
                        f.id.as_ref().map(|name| self.id(name)),
                        at(f.as_ref(), ExprKind::Function(Box::new(self.function(f)?))),
                        true,
                    ),
                    ExportDefaultDeclarationKind::ClassDeclaration(c) => (
                        c.id.as_ref().map(|name| self.id(name)),
                        at(c.as_ref(), self.class(c)?),
                        false,
                    ),
                    other => {
                        let Some(x) = other.as_expression() else {
                            return unsupported(s, "default export");
                        };
                        (None, self.expr(x)?, false)
                    }
                };
                // §16.2.3.7: an anonymous default export is named "default".
                let mut expr = expr;
                name_anonymous(&mut expr, "default");
                let i = binding.unwrap_or_else(|| {
                    let i = self.symbol_base + self.symbols.len();
                    self.symbols.push(h::Symbol {
                        name: "default".into(),
                        owner: self.scope_base,
                        global: true,
                        captured: false,
                        by_value: false,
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
                    self.exports.push((
                        sp.exported.name().to_string(),
                        self.symbol_base + symbol.index(),
                    ));
                }
                StmtKind::Empty
            }
            A::ImportDeclaration(i) if i.import_kind.is_type() => StmtKind::Empty,
            A::ImportDeclaration(i) if self.links.is_some() && i.phase.is_none() => {
                self.import_declaration(i);
                StmtKind::Empty
            }
            A::ExportFromDeclaration(e) if self.links.is_some() => {
                self.export_from(e);
                StmtKind::Empty
            }
            A::ExportAllDeclaration(e) if self.links.is_some() => {
                self.export_all(e);
                StmtKind::Empty
            }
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
                        let Some(target) = left.as_assignment_target() else {
                            return unsupported(left, "loop target");
                        };
                        match target.as_simple_assignment_target() {
                            Some(simple) => h::ForInTarget::Assignment(self.target(simple)?),
                            // `for ({a} in o)` destructures each key, as for-of does.
                            None => {
                                h::ForInTarget::Binding(self.assignment_pattern(target)?, false)
                            }
                        }
                    }
                };
                StmtKind::ForIn(target, self.expr(&f.right)?, Box::new(self.stmt(&f.body)?))
            }
            A::ForOfStatement(f) if !f.r#await || self.await_allowed() => {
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

/// NamedEvaluation (ECMA-262 §8.4.5): an anonymous function or class takes the
/// name of what it is assigned to.
pub(super) fn name_anonymous(value: &mut h::Expr, name: &str) {
    match &mut value.kind {
        h::ExprKind::Function(f) if f.display_name.is_empty() => f.display_name = name.into(),
        h::ExprKind::Class(class) if class.name.is_empty() => class.name = name.into(),
        _ => {}
    }
}
