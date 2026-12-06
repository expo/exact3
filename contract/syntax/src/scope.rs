//! Module scope (LLP 1091 D1/D4/D5): each file's names are its own
//! declarations and what its `use` lines name. The loader gives every
//! declaration a program-unique name and rewrites each file through its own
//! scope before the files are merged, so every later pass sees one flat
//! namespace in which a name means one declaration.

mod animation;
mod namespace;
use animation::{literal_roles, split_top};
pub use namespace::NamespaceTarget;

use crate::ast::*;
use crate::parser::SyntaxError;
use crate::Span;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// Status intrinsics resolve their target before looking up a function.
pub const STATUS_CALLS: &[&str] = &["pending", "failed", "failure", "current"];

/// The namespaces a top-level name lives in. Shapes and `fn`s share one:
/// both are called as `Name(…)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    /// `component`.
    Component,
    /// `shape`, `fn`, and a native module's sources and sends.
    Call,
    /// `style`.
    Style,
    /// `decoration`.
    Decoration,
    /// `atom` (LLP 1045.000).
    Atom,
    /// `keyframes`.
    Keyframes,
    /// `timeline`.
    Timeline,
}

impl Kind {
    /// The words a refusal uses.
    pub fn what(self) -> &'static str {
        match self {
            Kind::Component => "component",
            Kind::Call => "shape or function",
            Kind::Style => "style",
            Kind::Decoration => "decoration",
            Kind::Atom => "atom",
            Kind::Keyframes => "keyframes",
            Kind::Timeline => "timeline",
        }
    }
}

/// A name another loaded file declares, which a file does not see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Elsewhere {
    /// The declaring file, as a refusal shows it.
    pub file: String,
    /// The loader's index of that file.
    pub unit: usize,
    /// The declaration's own name, which a `use` names: a generated one
    /// (`Card__ui`) is not.
    pub declared: String,
    /// Every file that declares a name `declared` in this namespace, by
    /// the loader's index: more than one, and which is meant is the author's.
    pub declaring: Vec<usize>,
}

/// A reference to a name only another file declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    /// Its namespace.
    pub kind: Kind,
    /// The name as written.
    pub name: String,
    /// Where.
    pub span: Span,
}

/// One file's view of the program's names.
#[derive(Debug, Default)]
pub struct Scope {
    /// Each name this file may write, by namespace, to the program-unique
    /// name of the declaration it means: its own declarations and its uses.
    pub names: HashMap<(Kind, String), String>,
    /// The loader's index of this file, excluded from shared refusal lookups.
    pub unit: usize,
    /// Every declared name, to the first file that declares it, shared by
    /// every file's scope. A name another file declares and this file does
    /// not see ([`Scope::elsewhere`]) is refused with the `use` that would
    /// bring it rather than resolved behind the author's back.
    pub elsewhere: Arc<HashMap<(Kind, String), Elsewhere>>,
    /// Every reference [`rescope`] met to a name in `elsewhere`, in order:
    /// the loader refuses them together, naming each `use` line the file
    /// lacks, so one compile shows them all (rules: every failure in one run).
    pub missing: RefCell<Vec<Missing>>,
    /// Refusals that are no `use` line's to fix, reported with the missing
    /// names rather than ending the pass before them.
    pub refused: RefCell<Vec<SyntaxError>>,
    /// Whether a call names a roster function, which no file declares and
    /// every file sees: never another file's name, so never refused.
    pub roster: Option<fn(&str) -> bool>,
    /// The types the compiler declares (`PointerEvent`, `Geometry`, …):
    /// every file sees them, so another file's `fn` of the name is never
    /// what a type means.
    pub builtin_types: Arc<HashSet<String>>,
    /// The program-unique names that are shapes, not `fn`s: a call of a
    /// shape named `path` is the router's `path()`, as the checker reads it.
    pub shapes: Arc<HashSet<String>>,
    /// The program-unique names that are payload-bearing `enum` declarations.
    pub enums: Arc<HashSet<String>>,
    /// File-private namespace aliases (`use "<path>" as <Alias>`): NEVER copied
    /// into `names` (`LLP 1217.002` N2).
    pub namespaces: BTreeMap<String, Arc<NamespaceTarget>>,
    /// Namespace aliases referenced while rescoping this file (for event-aware
    /// `warn-unused-import`).
    pub used_namespaces: RefCell<HashSet<String>>,
    /// Lazily resolved namespace-qualified atoms `(bare_member, mangled)` for
    /// this file (`LLP 1217.002` N3).
    pub lazy_atoms: RefCell<BTreeMap<String, String>>,
    /// Existing local/named atom aliases (`bare -> mangled`) for collision checks.
    pub existing_atoms: HashMap<String, String>,
    /// Every file's shapes, by their declared and their generated name, to
    /// the files that declare them (the loader's index and the path a
    /// refusal shows), in the loader's order, shared by every file's scope.
    /// A shape another file declares that this file does not see as a shape
    /// ([`Scope::foreign_shape`]) is refused as a written type even when
    /// this file has a `fn` of the name, which is no type.
    pub foreign_shapes: Arc<HashMap<String, Vec<(usize, String)>>>,
    /// The program-unique names that are native modules' sources and sends
    /// (LLP 1133.001): a resource or a `send` naming one in scope takes its
    /// name, where a data source's name is left as written.
    pub modules: Arc<HashSet<String>>,
}

impl Scope {
    fn get(&self, kind: Kind, name: &str) -> Option<&str> {
        self.names.get(&(kind, name.to_owned())).map(String::as_str)
    }

    /// The declaration of a name another loaded file declares and this file
    /// does not see.
    pub fn elsewhere(&self, kind: Kind, name: &str) -> Option<&Elsewhere> {
        let key = (kind, name.to_owned());
        self.elsewhere
            .get(&key)
            .filter(|e| e.unit != self.unit && !self.names.contains_key(&key))
    }

    /// The file that declares a shape of `name` this file does not see as a
    /// shape, the last in the loader's order of the files other than this one.
    pub fn foreign_shape(&self, name: &str) -> Option<&str> {
        if self
            .lookup(Kind::Call, name)
            .is_some_and(|to| self.shapes.contains(to))
        {
            return None;
        }
        self.foreign_shapes
            .get(name)?
            .iter()
            .rev()
            .find(|(owner, _)| *owner != self.unit)
            .map(|(_, file)| file.as_str())
    }

    /// The program-unique name `name` means here; `Ok(None)` for a name no
    /// loaded file declares (a roster function, a primitive, a binding), left
    /// for later passes to resolve or refuse — and for one another file
    /// declares, recorded in `missing` for the loader to refuse.
    fn resolve(&self, kind: Kind, name: &str, span: Span) -> Result<Option<&str>, SyntaxError> {
        if let Some((ns, member)) = self.split_qualified(name) {
            return self.resolve_qualified(kind, ns, member, span);
        }
        if let Some(to) = self.get(kind, name) {
            return Ok(Some(to));
        }
        if self.elsewhere(kind, name).is_some() {
            self.missing.borrow_mut().push(Missing {
                kind,
                name: name.to_owned(),
                span,
            });
        }
        Ok(None)
    }

    /// A resource's or a `send`'s source: a module name in scope takes its
    /// program-unique name; any other is the data seam's, left as written.
    fn rename_source(&self, name: &mut String, span: Span) -> Result<(), SyntaxError> {
        if let Some((ns, member)) = self.split_qualified(name) {
            if let Some(to) = self.resolve_qualified(Kind::Call, ns, member, span)? {
                if self.modules.contains(to) {
                    *name = to.to_owned();
                } else {
                    self.refused.borrow_mut().push(SyntaxError {
                        id: "contract-use-unknown-member",
                        message: format!(
                            "`{ns}.{member}` is not a native module source or command"
                        ),
                        span,
                    });
                }
            }
            return Ok(());
        }
        if let Some(to) = self
            .get(Kind::Call, name)
            .filter(|to| self.modules.contains(*to))
        {
            *name = to.to_owned();
        }
        Ok(())
    }

    fn rename(&self, kind: Kind, name: &mut String, span: Span) -> Result<(), SyntaxError> {
        if let Some(to) = self.resolve(kind, name, span)? {
            if to != name {
                *name = to.to_owned();
            }
        }
        Ok(())
    }
}

/// Rewrite `file` through `scope`: its declarations take their
/// program-unique names, and every reference to a top-level name — a
/// component use, a call, a type, `class=`, the keyframes an `animation`
/// literal names, a `-exact-clock(Name)` literal — takes the name of the
/// declaration it means. `animation-timeline=Name` is left to
/// [`resolve_clock_timelines_in`](crate::clock::resolve_clock_timelines_in),
/// which knows the bindings that shadow it.
pub fn rescope(file: &mut File, scope: &Scope) -> Result<(), SyntaxError> {
    walk(file, scope, None)
}

/// Every name `file` binds locally: component members, parameters, and
/// `for`, `match`, arrow and `let` binders. The loader renames another
/// file's `fn` or shape of one of these names, so the type checker, which
/// calls a `fn` before a binding, never reaches past the binding to it.
pub fn bindings(file: &mut File) -> std::collections::HashSet<String> {
    let mut seen = Seen::default();
    walk(file, &Scope::default(), Some(&mut seen)).expect("an empty scope refuses nothing");
    seen.bound
}

/// Every name `file` calls as `name(…)`.
pub fn calls(file: &mut File) -> std::collections::HashSet<String> {
    let mut seen = Seen::default();
    walk(file, &Scope::default(), Some(&mut seen)).expect("an empty scope refuses nothing");
    seen.called
}

/// Every source named by a resource, send, command, placeholder or route.
pub fn sources(file: &mut File) -> std::collections::HashSet<String> {
    let mut seen = Seen::default();
    walk(file, &Scope::default(), Some(&mut seen)).expect("an empty scope refuses nothing");
    seen.sources
}

/// Collect module calls inside one component using the same scope walk as a file.
pub fn component_sources(component: &mut Component) -> std::collections::HashSet<String> {
    let mut seen = Seen::default();
    let mut rewriter = Rewriter {
        scope: &Scope::default(),
        locals: Vec::new(),
        bound: HashMap::new(),
        callable: Vec::new(),
        seen: Some(&mut seen),
    };
    rewriter
        .component(component, true)
        .expect("an empty scope refuses nothing");
    seen.sources
}

/// Every named type referenced by annotations in `file`.
pub fn type_names(file: &mut File) -> std::collections::HashSet<String> {
    let mut seen = Seen::default();
    walk(file, &Scope::default(), Some(&mut seen)).expect("an empty scope refuses nothing");
    seen.typed
}

/// What a collecting walk records.
#[derive(Default)]
struct Seen {
    bound: std::collections::HashSet<String>,
    called: std::collections::HashSet<String>,
    typed: std::collections::HashSet<String>,
    sources: std::collections::HashSet<String>,
}

fn walk(file: &mut File, scope: &Scope, seen: Option<&mut Seen>) -> Result<(), SyntaxError> {
    let mut r = Rewriter {
        scope,
        locals: Vec::new(),
        bound: HashMap::new(),
        callable: Vec::new(),
        seen,
    };
    let File {
        names,
        routes,
        uses: _,
        fonts: _,
        sounds: _,
        shapes,
        enums,
        styles,
        decorations,
        decoration_scopes: _,
        atoms,
        atom_scopes: _,
        keyframes,
        timelines,
        // A `@color-profile`'s dashed name is global, as in CSS.
        color_profiles: _,
        // The theme's names are the app's, as roles are (LLP 1095 D4).
        theme: _,
        design: _,
        package_designs: _,
        library: _,
        library_packages: _,
        fns,
        // A declared source's name is a source's, which no `use` scopes.
        sources,
        operations,
        explicit_app: _,
        vocab_imports: _,
        modules,
        tests,
        properties,
        launch: _,
        components,
        members,
        // Decided by the loader once the component is whole.
        deferred: _,
    } = file;
    if let Some(collections) = &mut names.collections {
        for decl in &mut collections.declarations {
            let mut ty = TypeExpr::Named(std::mem::take(&mut decl.shape), decl.shape_span);
            r.ty(&mut ty)?;
            let TypeExpr::Named(name, _) = ty else {
                unreachable!()
            };
            decl.shape = name;
        }
    }
    for m in modules {
        r.scope.rename(Kind::Call, &mut m.name, m.span)?;
        let words = m.words.iter_mut().flat_map(|w| &mut w.words);
        for field in m.options.iter_mut().chain(words) {
            r.ty(&mut field.ty)?;
        }
        for ty in m.answers.iter_mut().chain(&mut m.args) {
            r.ty(ty)?;
        }
    }
    for source in sources {
        r.params(&mut source.params)?;
        r.ty(&mut source.shape)?;
    }
    for op in operations {
        r.params(&mut op.params)?;
        let mark = r.bind_spanned(op.params.iter().map(|p| (p.name.clone(), p.span)));
        for step in &mut op.steps {
            match step {
                OperationStep::Require { cond, .. } => r.expr(cond)?,
                OperationStep::Get {
                    slot, keys, span, ..
                } => {
                    r.exprs(keys)?;
                    r.bind_spanned([(slot.clone(), *span)]);
                }
                OperationStep::Set { fields, .. } => {
                    for (_, expr, _) in fields {
                        r.expr(expr)?;
                    }
                }
            }
        }
        r.unbind(mark);
    }
    for shape in shapes {
        r.scope.rename(Kind::Call, &mut shape.name, shape.span)?;
        for field in &mut shape.fields {
            r.ty(&mut field.ty)?;
            if let Some(def) = &mut field.default {
                r.expr(def)?;
            }
        }
    }
    for decl in enums {
        r.scope.rename(Kind::Call, &mut decl.name, decl.span)?;
        for variant in &mut decl.variants {
            for field in &mut variant.fields {
                r.ty(&mut field.ty)?;
            }
        }
    }
    for style in styles {
        r.scope.rename(Kind::Style, &mut style.name, style.span)?;
        let saved = r.locals.len();
        for p in &mut style.params {
            if let Some(ty) = &mut p.ty {
                r.ty(ty)?;
            }
            if let Some(def) = &mut p.default {
                r.expr(def)?;
            }
            r.scope.check_binder_shadow(&p.name, p.span);
            r.locals.push(p.name.clone());
        }
        r.attrs(&mut style.attrs)?;
        r.locals.truncate(saved);
    }
    for decoration in decorations {
        r.scope
            .rename(Kind::Decoration, &mut decoration.name, decoration.span)?;
        r.attrs(&mut decoration.attrs)?;
    }
    for atom in atoms {
        r.scope.rename(Kind::Atom, &mut atom.name, atom.span)?;
        r.attrs(&mut atom.attrs)?;
    }
    for k in keyframes {
        r.scope.rename(Kind::Keyframes, &mut k.name, k.span)?;
        for frame in &mut k.frames {
            r.attrs(&mut frame.attrs)?;
        }
    }
    for t in timelines {
        r.scope.rename(Kind::Timeline, &mut t.name, t.span)?;
    }
    for f in fns {
        r.scope.rename(Kind::Call, &mut f.name, f.span)?;
        r.params(&mut f.params)?;
        r.ty(&mut f.ret)?;
        let mark = r.bind_spanned(f.params.iter().map(|p| (p.name.clone(), p.span)));
        r.expr(&mut f.body)?;
        r.unbind(mark);
    }
    if let Some(routes) = routes {
        r.routes_decl(routes)?;
    }
    for test in tests {
        for step in &mut test.steps {
            if let Step::ExpectState { value, .. } = step {
                r.expr(value)?;
            }
        }
    }
    for prop in properties {
        r.property(prop)?;
    }
    for c in components {
        r.component(c, true)?;
    }
    // A members block's name is the component's that lists it, not a
    // declaration of this file's.
    if let Some(block) = members {
        r.component(block, false)?;
    }
    Ok(())
}

struct Rewriter<'a> {
    scope: &'a Scope,
    /// The bindings in scope where the rewrite stands — a component's
    /// members, an action's or `fn`'s parameters, `for`, `match`, arrow and
    /// `let` binders. A call of one is the binding's, never a top-level name.
    locals: Vec<String>,
    /// Counts keep an outer binding visible after an inner binding is removed.
    bound: HashMap<String, usize>,
    /// For each of `locals`, whether it is an action, prop or inject: the
    /// innermost binding of `t` being one stops `t(…)` being the strings
    /// intrinsic, as the type checker reads it.
    callable: Vec<bool>,
    /// Every binding seen, when collecting them.
    seen: Option<&'a mut Seen>,
}

/// The written types no declaration can be (`types` reads them first).
const PRIMITIVES: [&str; 4] = ["number", "string", "bool", "unit"];

type R = Result<(), SyntaxError>;

impl Rewriter<'_> {
    fn component(&mut self, c: &mut Component, declared: bool) -> R {
        let Component {
            name,
            props,
            injects,
            provides,
            slot: _,
            states,
            persist: _,
            derives,
            resources,
            mutations,
            actions,
            tasks,
            sequences,
            tools: _,
            budgets: _,
            requires,
            properties,
            view,
            params: _,
            anatomy: _,
            members,
            span,
        } = c;
        if declared {
            self.scope.rename(Kind::Component, name, *span)?;
        }
        // In the order the type checker brings them into scope: props and
        // injects (a members block's are its component's); each state, seen
        // by those after it; the members the component's other files
        // declare (LLP 1091.002 D5); then the rest.
        let mark = self.locals.len();
        self.bind_callable_spanned(members.props.iter().map(|n| (n.clone(), *span)));
        self.bind_callable_spanned(
            props
                .iter()
                .chain(injects.iter())
                .map(|p| (p.name.clone(), p.span)),
        );
        self.params(props)?;
        self.params(injects)?;
        for b in states.iter_mut() {
            self.expr(&mut b.expr)?;
            self.bind_spanned([(b.name.clone(), b.span)]);
        }
        for (name, callable) in &members.outer {
            self.bind_as_spanned([(name.clone(), *span)], *callable);
        }
        self.bind_spanned(
            derives
                .iter()
                .map(|b| (b.name.clone(), b.span))
                .chain(resources.iter().map(|r| (r.name.clone(), r.span)))
                .chain(mutations.iter().map(|m| (m.name.clone(), m.span))),
        );
        self.bind_callable_spanned(actions.iter().map(|a| (a.name.clone(), a.span)));
        for b in provides.iter_mut().chain(derives) {
            self.expr(&mut b.expr)?;
        }
        for res in resources {
            self.source(&res.source);
            self.scope.rename_source(&mut res.source, res.span)?;
            // Over a list, the arguments and the key read the element.
            let inner = match &mut res.each {
                Some(each) => {
                    self.expr(&mut each.list)?;
                    let inner = self.bind_spanned([(each.item.clone(), res.span)]);
                    if let Some(key) = &mut each.key {
                        self.expr(key)?;
                    }
                    Some(inner)
                }
                None => None,
            };
            self.exprs(&mut res.args)?;
            if let Some(inner) = inner {
                self.unbind(inner);
            }
            self.ty(&mut res.shape)?;
            if let Some(p) = &mut res.placeholder {
                self.source(&p.source);
                self.scope.rename_source(&mut p.source, p.span)?;
                self.exprs(&mut p.args)?;
            }
        }
        for m in mutations {
            self.ty(&mut m.shape)?;
        }
        for a in &mut *actions {
            self.params(&mut a.params)?;
            let inner = self.bind_spanned(a.params.iter().map(|p| (p.name.clone(), p.span)));
            for req in &mut a.requires {
                self.expr(&mut req.expr)?;
            }
            self.stmts(&mut a.body)?;
            self.unbind(inner);
        }
        for req in requires {
            self.expr(&mut req.expr)?;
        }
        for prop in properties {
            let inner = if let PropertyKind::After(act_name) = &prop.kind {
                actions
                    .iter()
                    .find(|a| a.name == *act_name)
                    .map(|a| self.bind_spanned(a.params.iter().map(|p| (p.name.clone(), p.span))))
            } else {
                None
            };
            self.property(prop)?;
            if let Some(mark) = inner {
                self.unbind(mark);
            }
        }
        for t in tasks {
            self.expr(&mut t.timer.0)?;
            for e in t.gate.iter_mut().chain(t.key.iter_mut()) {
                self.expr(e)?;
            }
        }
        for q in sequences {
            let options = q.options.iter_mut().map(|o| &mut o.1);
            for e in q
                .gate
                .iter_mut()
                .chain(q.key.iter_mut())
                .chain([&mut q.tracks])
                .chain(options)
            {
                self.expr(e)?;
            }
        }
        self.nodes(view)?;
        self.unbind(mark);
        Ok(())
    }

    fn property(&mut self, prop: &mut PropertyDecl) -> R {
        for line in &mut prop.lines {
            if let PropertyForm::Expr(expr) = &mut line.form {
                self.expr(expr)?;
            }
        }
        Ok(())
    }

    fn routes_decl(&mut self, routes: &mut RoutesDecl) -> R {
        for field in &mut routes.fields {
            if field.name == "shell" {
                match &mut field.value {
                    Expr::Ident(name, span) => self.scope.rename(Kind::Component, name, *span)?,
                    Expr::Member(base, member, span) => {
                        if let Expr::Ident(ns, _) = base.as_ref() {
                            if self.scope.namespaces.contains_key(ns) {
                                let span = *span;
                                if let Some(to) = self.scope.resolve_qualified(
                                    Kind::Component,
                                    ns,
                                    member,
                                    span,
                                )? {
                                    field.value = Expr::Ident(to.to_owned(), span);
                                }
                            }
                        }
                    }
                    _ => self.expr(&mut field.value)?,
                }
            } else {
                self.expr(&mut field.value)?;
            }
        }
        for row in &mut routes.rows {
            if let Some(comp) = &mut row.component {
                self.scope.rename(Kind::Component, comp, row.span)?;
            }
            for p in &mut row.path_params {
                if let RouteParamKindAst::Enum(name) = &mut p.kind {
                    self.scope.rename_enum_name(name, p.span)?;
                }
            }
            for p in &mut row.query_params {
                if let RouteParamKindAst::Enum(name) = &mut p.kind {
                    self.scope.rename_enum_name(name, p.span)?;
                }
            }
            if let Some(guard) = &mut row.guard {
                self.expr(&mut guard.condition)?;
            }
            for field in &mut row.fields {
                match (&*field.name, &mut field.value) {
                    ("pages", Expr::Call(source, args, _)) => {
                        self.source(source);
                        self.scope.rename_source(source, field.span)?;
                        self.exprs(args)?;
                    }
                    _ => self.expr(&mut field.value)?,
                }
            }
        }
        for redir in &mut routes.redirects {
            for p in &mut redir.typed_params {
                if let RouteParamKindAst::Enum(name) = &mut p.kind {
                    self.scope.rename_enum_name(name, p.span)?;
                }
            }
        }
        Ok(())
    }

    /// Bring `names` into scope; returns the mark to unbind back to.
    fn bind_spanned(&mut self, names: impl IntoIterator<Item = (String, Span)>) -> usize {
        self.bind_as_spanned(names, false)
    }

    /// Bring actions, props or injects into scope.
    fn bind_callable_spanned(&mut self, names: impl IntoIterator<Item = (String, Span)>) -> usize {
        self.bind_as_spanned(names, true)
    }

    fn unbind(&mut self, mark: usize) {
        for name in self.locals.drain(mark..) {
            if let Some(count) = self.bound.get_mut(&name) {
                *count -= 1;
                if *count == 0 {
                    self.bound.remove(&name);
                }
            }
        }
        self.callable.truncate(mark);
    }

    /// Whether the innermost binding of `t` is an action, prop or inject.
    fn callable_t(&self) -> bool {
        self.locals
            .iter()
            .rposition(|l| l == "t")
            .is_some_and(|i| self.callable[i])
    }

    fn bind_as_spanned(
        &mut self,
        names: impl IntoIterator<Item = (String, Span)>,
        callable: bool,
    ) -> usize {
        let mark = self.locals.len();
        for (name, span) in names {
            self.scope.check_binder_shadow(&name, span);
            self.locals.push(name);
        }
        for name in &self.locals[mark..] {
            *self.bound.entry(name.clone()).or_default() += 1;
        }
        self.callable.resize(self.locals.len(), callable);
        if let Some(seen) = self.seen.as_deref_mut() {
            seen.bound.extend(self.locals[mark..].iter().cloned());
        }
        mark
    }

    fn local(&self, name: &str) -> bool {
        self.bound.contains_key(name)
    }

    fn params(&mut self, params: &mut [Param]) -> R {
        for p in params {
            if let Some(ty) = &mut p.ty {
                self.ty(ty)?;
            }
            if let Some(def) = &mut p.default {
                self.expr(def)?;
            }
        }
        Ok(())
    }

    fn ty(&mut self, ty: &mut TypeExpr) -> R {
        if let TypeExpr::Named(name, _) = ty {
            if let Some(seen) = self.seen.as_deref_mut() {
                seen.typed.insert(name.clone());
            }
        }
        match ty {
            TypeExpr::Named(name, _) if PRIMITIVES.contains(&name.as_str()) => Ok(()),
            // A type is a shape or enum, never a `fn`.
            TypeExpr::Named(name, span) => {
                if let Some((ns, member)) = self.scope.split_qualified(name) {
                    if let Some(to) = self
                        .scope
                        .resolve_qualified(Kind::Call, ns, member, *span)?
                    {
                        if self.scope.shapes.contains(to) || self.scope.enums.contains(to) {
                            *name = to.to_owned();
                        } else {
                            self.scope.push_not_type(ns, member, *span);
                        }
                    }
                    return Ok(());
                }
                match self.scope.get(Kind::Call, name) {
                    Some(to) if self.scope.shapes.contains(to) || self.scope.enums.contains(to) => {
                        self.scope.rename(Kind::Call, name, *span)
                    }
                    _ if self.scope.builtin_types.contains(name.as_str()) || name == "action" => {
                        Ok(())
                    }
                    None => self.scope.rename(Kind::Call, name, *span),
                    Some(_) => {
                        if let Some(file) = self.scope.foreign_shape(name) {
                            self.scope.refused.borrow_mut().push(SyntaxError {
                                id: "contract-use-missing",
                                message: format!(
                                    "`{name}` is a shape declared in `{file}`, and this file's `{name}` is a `fn`; rename one, then name the shape in a `use` (LLP 1091 D1)"
                                ),
                                span: *span,
                            });
                        }
                        Ok(())
                    }
                }
            }
            TypeExpr::Enum(..) => Ok(()),
            TypeExpr::Id(entity, _, span) => {
                if let Some((ns, member)) = self.scope.split_qualified(entity) {
                    if let Some(to) = self
                        .scope
                        .resolve_qualified(Kind::Call, ns, member, *span)?
                    {
                        if self.scope.shapes.contains(to) {
                            *entity = to.to_owned();
                        } else {
                            self.scope.push_not_shape(ns, member, *span);
                        }
                    }
                } else if let Some(to) = self.scope.get(Kind::Call, entity) {
                    if self.scope.shapes.contains(to) {
                        self.scope.rename(Kind::Call, entity, *span)?;
                    }
                }
                Ok(())
            }
            TypeExpr::Option(inner, _)
            | TypeExpr::List(inner, _)
            | TypeExpr::BoundedList(inner, _, _)
            | TypeExpr::Set(inner, _) => self.ty(inner),
            TypeExpr::Map(k, v, _) => {
                self.ty(k)?;
                self.ty(v)
            }
        }
    }

    fn source(&mut self, name: &str) {
        if let Some(seen) = &mut self.seen {
            seen.sources.insert(name.to_owned());
        }
    }

    fn stmts(&mut self, stmts: &mut [Stmt]) -> R {
        let mark = self.locals.len();
        for stmt in stmts {
            match stmt {
                Stmt::Let { name, expr, span } => {
                    self.expr(expr)?;
                    self.bind_spanned([(name.clone(), *span)]);
                }
                Stmt::Assign { expr, .. } => self.expr(expr)?,
                // A send that answers nothing is a statement (LLP 1133.004 D5).
                Stmt::Command { name, args, span } => {
                    if name != crate::CANCEL_CMD {
                        self.source(name);
                        self.scope.rename_source(name, *span)?;
                    }
                    self.exprs(args)?
                }
                Stmt::Send {
                    source, args, span, ..
                } => {
                    self.source(source);
                    self.scope.rename_source(source, *span)?;
                    self.exprs(args)?
                }
                Stmt::Refresh { .. } => {}
                Stmt::If {
                    cond,
                    then,
                    otherwise,
                    ..
                } => {
                    self.expr(cond)?;
                    self.stmts(then)?;
                    self.stmts(otherwise)?;
                }
                Stmt::Match {
                    subject,
                    some,
                    none,
                    span,
                } => {
                    self.expr(subject)?;
                    let inner = self.bind_spanned([(some.0.clone(), *span)]);
                    self.stmts(&mut some.1)?;
                    self.unbind(inner);
                    self.stmts(none)?;
                }
                // The parser never makes a call (LLP 1089); expansion does,
                // after every file is in one scope.
                Stmt::Call { args, body, .. } => {
                    self.exprs(args)?;
                    self.stmts(body)?;
                }
            }
        }
        self.unbind(mark);
        Ok(())
    }

    fn nodes(&mut self, nodes: &mut [Node]) -> R {
        for node in nodes {
            match node {
                Node::Element {
                    tag,
                    positional,
                    attrs,
                    children,
                    ..
                } => {
                    self.exprs(positional)?;
                    self.element_attrs(tag == "canvas", attrs)?;
                    self.nodes(children)?;
                }
                Node::Use {
                    name,
                    args,
                    children,
                    span,
                } => {
                    self.scope.rename(Kind::Component, name, *span)?;
                    // A component's argument is a value: `class`, `animation`
                    // and the like are the child's props, not its style rows.
                    for arg in args.iter_mut() {
                        self.expr(&mut arg.value)?;
                    }
                    self.nodes(children)?;
                }
                Node::Children { .. } => {}
                Node::When {
                    cond,
                    then,
                    otherwise,
                    ..
                } => {
                    self.expr(cond)?;
                    self.nodes(then)?;
                    self.nodes(otherwise)?;
                }
                Node::Each {
                    var,
                    index,
                    list,
                    key,
                    body,
                    span,
                    ..
                } => {
                    self.expr(list)?;
                    let mark = self.bind_spanned(
                        std::iter::once((var.clone(), *span))
                            .chain(index.clone().map(|i| (i, *span))),
                    );
                    self.expr(key)?;
                    self.nodes(body)?;
                    self.unbind(mark);
                }
                Node::Match {
                    subject,
                    some,
                    none,
                    span,
                    ..
                } => {
                    self.expr(subject)?;
                    let mark = self.bind_spanned([(some.0.clone(), *span)]);
                    self.nodes(&mut some.1)?;
                    self.unbind(mark);
                    self.nodes(none)?;
                }
            }
        }
        Ok(())
    }

    fn attrs(&mut self, attrs: &mut [Attr]) -> R {
        self.element_attrs(false, attrs)
    }

    /// `canvas` owns `surface` (lower/src/lib.rs): only there is a
    /// `surface=name(args)` head the drawing module's; on any other element
    /// or component argument it is a call like any other.
    fn element_attrs(&mut self, canvas: bool, attrs: &mut [Attr]) -> R {
        for a in attrs {
            if let Some((ns, _)) = self.scope.split_qualified(&a.name) {
                self.scope
                    .used_namespaces
                    .borrow_mut()
                    .insert(ns.to_owned());
            }
            match a.name.as_str() {
                "class" => self.class(&mut a.value)?,
                "style" if !matches!(a.value, Expr::Str(..)) => {
                    self.style_expr(&mut a.value)?;
                    continue;
                }
                "atoms" => {
                    if let Expr::Str(text, span) = &mut a.value {
                        self.scope.rewrite_atoms_str(text, *span)?;
                    }
                }
                "animation" | "-exact-exit-animation" => self.animation(&mut a.value, true)?,
                "animation-name" | "animationName" => self.animation(&mut a.value, false)?,
                "animation-timeline" | "animationTimeline" => self.timeline(&mut a.value)?,
                // `surface=name(args)`: the name is the drawing module's, not
                // a function (types/checks.rs); only its arguments are Contract.
                "surface" if canvas => {
                    if let Expr::Call(_, args, _) = &mut a.value {
                        self.exprs(args)?;
                        continue;
                    }
                }
                _ => {}
            }
            self.expr(&mut a.value)?;
        }
        Ok(())
    }

    /// `class=Name` and `class=(c ? A : B)` name styles (LLP 1017 P6).
    fn class(&mut self, value: &mut Expr) -> R {
        match value {
            Expr::Ident(name, span) => self.scope.rename(Kind::Style, name, *span),
            Expr::Member(base, member, span) => {
                if let Expr::Ident(ns, _) = base.as_ref() {
                    if self.scope.namespaces.contains_key(ns) {
                        let span = *span;
                        if let Some(to) =
                            self.scope
                                .resolve_qualified(Kind::Style, ns, member, span)?
                        {
                            *value = Expr::Ident(to.to_owned(), span);
                        }
                    }
                }
                Ok(())
            }
            Expr::Ternary(_, yes, no, _) => {
                self.class(yes)?;
                self.class(no)
            }
            _ => Ok(()),
        }
    }

    /// Composable `style=[base, active ? on : none, optionChip(active)]` (`LLP 1217.000` D5 §3).
    fn style_expr(&mut self, value: &mut Expr) -> R {
        match value {
            Expr::None(_) => Ok(()),
            Expr::Ident(name, span) => self.scope.rename(Kind::Style, name, *span),
            Expr::Member(base, member, span) => {
                if let Expr::Ident(ns, _) = base.as_ref() {
                    if self.scope.namespaces.contains_key(ns) {
                        let span = *span;
                        if let Some(to) =
                            self.scope
                                .resolve_qualified(Kind::Style, ns, member, span)?
                        {
                            *value = Expr::Ident(to.to_owned(), span);
                        }
                        return Ok(());
                    }
                }
                self.expr(value)
            }
            Expr::Call(name, args, span) => {
                self.scope.rename(Kind::Style, name, *span)?;
                self.exprs(args)
            }
            Expr::List(items, _) => {
                for item in items {
                    self.style_expr(item)?;
                }
                Ok(())
            }
            Expr::Ternary(cond, yes, no, _) => {
                self.expr(cond)?;
                self.style_expr(yes)?;
                self.style_expr(no)
            }
            Expr::Match {
                subject,
                var,
                some,
                none,
                span,
            } => {
                self.expr(subject)?;
                let mark = self.bind_spanned([(var.clone(), *span)]);
                self.style_expr(some)?;
                self.unbind(mark);
                self.style_expr(none)
            }
            Expr::EnumMatch { subject, arms, .. } => {
                self.expr(subject)?;
                for arm in arms {
                    if let Some(q) = &mut arm.qualifier {
                        self.scope.rename_enum_name(q, arm.span)?;
                    }
                    for (or_qual, _) in &mut arm.or_variants {
                        if let Some(q) = or_qual {
                            self.scope.rename_enum_name(q, arm.span)?;
                        }
                    }
                    let mark =
                        self.bind_spanned(arm.bindings.iter().map(|b| (b.clone(), arm.span)));
                    if let Some(guard) = &mut arm.guard {
                        self.expr(guard)?;
                    }
                    self.style_expr(&mut arm.body)?;
                    self.unbind(mark);
                }
                Ok(())
            }
            other => self.expr(other),
        }
    }

    /// The keyframes an `animation` literal names, where it is written (D5).
    /// In a shorthand that is each comma-separated animation's first word
    /// that is not one of CSS's animation keywords or a number, as CSS reads
    /// it; in `animation-name`, each item. A name computed as the app runs is
    /// matched against the table as it is today: no file can be said to have
    /// written it.
    fn animation(&mut self, value: &mut Expr, shorthand: bool) -> R {
        match value {
            Expr::Str(text, span) => {
                let span = *span;
                let mut parts = [Part::Text(text)];
                self.keyframes_in(&mut parts, shorthand, span)
            }
            Expr::Template(template, span) => {
                let span = *span;
                let mut parts: Vec<Part<'_>> = template
                    .iter_mut()
                    .map(|part| match part {
                        TemplatePart::Text(text) => Part::Text(text),
                        TemplatePart::Expr(_) => Part::Computed,
                    })
                    .collect();
                self.keyframes_in(&mut parts, shorthand, span)
            }
            Expr::Ternary(_, yes, no, _) => {
                self.animation(yes, shorthand)?;
                self.animation(no, shorthand)
            }
            Expr::Match { some, none, .. } => {
                self.animation(some, shorthand)?;
                self.animation(none, shorthand)
            }
            _ => Ok(()),
        }
    }

    /// Resolve and rename the keyframes names in a literal's text parts,
    /// read with `motion`'s own [`Slots`], as its grammar reads the
    /// shorthand: split at top-level commas and spaces, each animation's
    /// parts taking, in turn, a time, an easing, a count, a direction, a fill
    /// mode, a play state, and then the name — so a keyword whose slot is
    /// full is the name, and a keyword in any case is the keyword. A computed
    /// part's role is unknown until it runs; it fills no slot.
    fn keyframes_in(&self, parts: &mut [Part<'_>], shorthand: bool, span: Span) -> R {
        const HOLE: char = '\u{1}';
        let combined: String = parts
            .iter()
            .map(|part| match part {
                Part::Text(text) => text.as_str(),
                Part::Computed => "\u{1}",
            })
            .collect();
        let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
        for (at, decl) in split_top(&combined, ',', 0) {
            // As `motion` reads it: each animation trimmed, then split at
            // spaces alone.
            let lead = decl.len() - decl.trim_start().len();
            let tokens: Vec<(usize, &str)> = split_top(decl.trim(), ' ', at + lead)
                .into_iter()
                .filter(|(_, t)| !t.is_empty())
                .collect();
            // A computed part's slot is known when its text says it
            // (`steps(${n}, …)`, `${d}ms`); otherwise it may be any. Every
            // reading `motion` would accept is tried: a literal is renamed
            // when it is the name in every one, left when it is the name in
            // none, and where it is the name in some but not others and also
            // renamed keyframes, no rename is right, so the compile is
            // refused (LLP 1091 §20).
            let names: Vec<(usize, &str)> = if shorthand {
                let roles = literal_roles(&tokens, HOLE, |t| {
                    let bare = t.trim_matches(|c| c == '"' || c == '\'');
                    self.scope.split_qualified(bare).is_some()
                });
                // A computed comma may make more than one animation here, each
                // with its name: every literal that is always a name.
                let mut names = Vec::new();
                for (i, &(at, t)) in tokens.iter().enumerate() {
                    if t.contains(HOLE) {
                        continue;
                    }
                    let (can_name, can_other) = roles[i];
                    let all = can_name && !can_other;
                    let some = can_name && can_other;
                    if all {
                        names.push((at, t));
                    } else if some {
                        let bare = t.trim_matches(|c| c == '"' || c == '\'');
                        if self
                            .scope
                            .get(Kind::Keyframes, bare)
                            .is_some_and(|to| to != bare)
                        {
                            return Err(SyntaxError {
                                id: "contract-animation-ambiguous",
                                message: format!(
                                    "`{t}` beside a computed value is the animation's name or a keyword depending on the value when it runs, and `{t}` here is keyframes another file's `{t}` renamed; quote the name (`'{bare}'`) or name the keyframes otherwise (LLP 1091 D5)"
                                ),
                                span,
                            });
                        }
                    }
                }
                names
            } else {
                // In `animation-name` each item is one name; a computed comma
                // may separate literals, so every literal is a name.
                tokens
                    .into_iter()
                    .filter(|(_, t)| !t.contains(HOLE))
                    .collect()
            };
            for (start, token) in names {
                let quoted = token.len() >= 2
                    && ((token.starts_with('"') && token.ends_with('"'))
                        || (token.starts_with('\'') && token.ends_with('\'')));
                let (name, start) = if quoted {
                    (&token[1..token.len() - 1], start + 1)
                } else {
                    (token, start)
                };
                // `none` is no name, in any case unquoted (`motion` drops it).
                if name == "none" || (!quoted && name.eq_ignore_ascii_case("none")) {
                    continue;
                }
                if let Some(to) = self.scope.resolve(Kind::Keyframes, name, span)? {
                    if to != name {
                        edits.push((start..start + name.len(), to.to_owned()));
                    }
                }
            }
        }
        if edits.is_empty() {
            return Ok(());
        }
        let mut out = combined;
        for (range, to) in edits.into_iter().rev() {
            out.replace_range(range, &to);
        }
        let mut segments = out.split(HOLE);
        let mut segment = segments.next();
        for part in parts.iter_mut() {
            match part {
                Part::Text(text) => {
                    if let Some(to) = segment.take() {
                        if text.as_str() != to {
                            **text = to.to_owned();
                        }
                    }
                }
                Part::Computed => segment = segments.next(),
            }
        }
        Ok(())
    }

    /// A `-exact-clock(Name)` literal names a timeline where it is written (D5); a
    /// bare name is the clock pass's.
    fn timeline(&mut self, value: &mut Expr) -> R {
        match value {
            // A bare name is the clock pass's to rewrite; one another file
            // declares and this file neither names nor binds is recorded with
            // the file's other missing names (§21).
            Expr::Ident(name, span) => {
                if !self.local(name) && self.scope.get(Kind::Timeline, name).is_none() {
                    self.scope.resolve(Kind::Timeline, name, *span)?;
                }
                Ok(())
            }
            Expr::Member(base, member, span) => {
                if let Expr::Ident(ns, _) = base.as_ref() {
                    if self.scope.namespaces.contains_key(ns) {
                        let span = *span;
                        if let Some(to) =
                            self.scope
                                .resolve_qualified(Kind::Timeline, ns, member, span)?
                        {
                            *value = Expr::Str(format!("-exact-clock({to})"), span);
                        }
                    }
                }
                Ok(())
            }
            Expr::Str(text, span) => {
                let Some(name) = text
                    .trim()
                    .strip_prefix("-exact-clock(")
                    .and_then(|rest| rest.strip_suffix(')'))
                    .map(str::trim)
                else {
                    return Ok(());
                };
                if let Some(to) = self.scope.resolve(Kind::Timeline, name, *span)? {
                    if to != name {
                        *text = format!("-exact-clock({to})");
                    }
                }
                Ok(())
            }
            Expr::Ternary(_, yes, no, _) => {
                self.timeline(yes)?;
                self.timeline(no)
            }
            Expr::Match { some, none, .. } => {
                self.timeline(some)?;
                self.timeline(none)
            }
            // A template with no interpolation is a literal too.
            Expr::Template(parts, span) => {
                if let [TemplatePart::Text(text)] = parts.as_slice() {
                    let mut literal = Expr::Str(text.clone(), *span);
                    self.timeline(&mut literal)?;
                    if let Expr::Str(to, _) = literal {
                        parts[0] = TemplatePart::Text(to);
                    }
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn exprs(&mut self, exprs: &mut [Expr]) -> R {
        for e in exprs {
            self.expr(e)?;
        }
        Ok(())
    }

    fn expr(&mut self, e: &mut Expr) -> R {
        match e {
            Expr::Call(name, args, span) => {
                if let Some(seen) = self.seen.as_deref_mut() {
                    seen.called.insert(name.clone());
                }
                if let Some((ns, member)) = self.scope.split_qualified(name) {
                    if let Some(to) = self
                        .scope
                        .resolve_qualified(Kind::Call, ns, member, *span)?
                    {
                        if self.scope.enums.contains(to) {
                            self.scope.push_enum_called(ns, member, *span);
                        } else {
                            *name = to.to_owned();
                        }
                    }
                    return self.exprs(args);
                }
                // As the type checker reads a call: this file's `fn` or
                // shape first, then a binding, then the roster.
                let declared = self.scope.names.contains_key(&(Kind::Call, name.clone()));
                let roster = self.scope.roster.is_some_and(|f| f(name));
                // `pending` and `failed` are read before any `fn`, and `t`
                // before any but an action or prop of its name.
                let routing = name == "path"
                    && self
                        .scope
                        .get(Kind::Call, name)
                        .is_none_or(|to| self.scope.shapes.contains(to));
                // `t` is the strings intrinsic unless a `fn t` is in the
                // program (this file's, renamed with it) or an action, prop or
                // inject of the name is the innermost binding.
                let intrinsic = routing
                    || name == "formatId"
                    || name.starts_with('@')
                    || STATUS_CALLS.contains(&name.as_str())
                    || (name == "t" && !declared && !self.callable_t());
                if !intrinsic && (declared || !(self.local(name) || roster)) {
                    self.scope.rename(Kind::Call, name, *span)?;
                }
                self.exprs(args)
            }
            Expr::Typed(inner, ty, _) => {
                self.expr(inner)?;
                self.ty(ty)
            }
            Expr::ParseId {
                entity, expr, span, ..
            } => {
                if let Some((ns, member)) = self.scope.split_qualified(entity) {
                    if let Some(to) = self
                        .scope
                        .resolve_qualified(Kind::Call, ns, member, *span)?
                    {
                        if self.scope.shapes.contains(to) {
                            *entity = to.to_owned();
                        } else {
                            self.scope.push_not_shape(ns, member, *span);
                        }
                    }
                } else if let Some(to) = self.scope.get(Kind::Call, entity) {
                    if self.scope.shapes.contains(to) {
                        self.scope.rename(Kind::Call, entity, *span)?;
                    }
                }
                self.expr(expr)
            }
            Expr::EnumVariant {
                enum_name,
                args,
                span,
                ..
            } => {
                self.scope.rename_enum_name(enum_name, *span)?;
                self.exprs(args)
            }
            Expr::EnumMatch { subject, arms, .. } => {
                self.expr(subject)?;
                for arm in arms {
                    if let Some(q) = &mut arm.qualifier {
                        self.scope.rename_enum_name(q, arm.span)?;
                    }
                    for (or_qual, _) in &mut arm.or_variants {
                        if let Some(q) = or_qual {
                            self.scope.rename_enum_name(q, arm.span)?;
                        }
                    }
                    let mark =
                        self.bind_spanned(arm.bindings.iter().map(|b| (b.clone(), arm.span)));
                    if let Some(guard) = &mut arm.guard {
                        self.expr(guard)?;
                    }
                    self.expr(&mut arm.body)?;
                    self.unbind(mark);
                }
                Ok(())
            }
            Expr::Member(base, member, span) => {
                if let Expr::Ident(ns, _) = base.as_ref() {
                    if self.scope.namespaces.contains_key(ns) && !self.local(ns) {
                        self.scope.push_stray_member(ns, member, *span);
                        return Ok(());
                    }
                }
                self.expr(base)
            }
            Expr::Ident(name, span) => {
                if self.scope.namespaces.contains_key(name) && !self.local(name) {
                    self.scope.push_bare_namespace(name, *span);
                }
                Ok(())
            }
            _ => {
                let espan = e.span();
                for (child, binds) in e.scoped_operands_mut() {
                    let mark = self.bind_spanned(binds.iter().map(|b| (b.to_string(), espan)));
                    self.expr(child)?;
                    self.unbind(mark);
                }
                Ok(())
            }
        }
    }
}

/// One part of an `animation` literal: text to read, or a computed value.
enum Part<'a> {
    Text(&'a mut String),
    Computed,
}
