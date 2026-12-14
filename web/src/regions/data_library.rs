//! The data split's shared library (LLP 1191 D2.3): what every route module repeats, moved
//! once into the runtime module.
//!
//! Each route module is its route's whole activation, and the control, resource, mutation and
//! router machinery in it is the same in every route. A top-level function, or a declaration
//! whose initializers run nothing (functions, literals, empty collections), whose text is the
//! same in every route module moves into `regionLibrary`, a function of the runtime module:
//! a constant when no code reassigns it, a `let` when no route destructures into it. A route
//! module calls it first with `$c`, the explicit context of its own bindings that the moved
//! code reads (a getter each, or the value of a hoisted function) or writes (a setter). It
//! binds the moved constants it uses from the result, `$l`, and reads and writes each moved
//! `let` through `$l`'s accessors. Moved code reads its siblings directly and its route only
//! through `$c`, so a route module keeps what differs and the runtime, fetched once per
//! document, holds the rest. Running nothing, a moved declaration means the same declared
//! first as where it stood.
use crate::chunk_api::CONTEXT;
use oxc_ast::{ast, AstKind};
use oxc_span::GetSpan;
use std::collections::{BTreeMap, BTreeSet};

/// The runtime's function that declares the shared code; a route module receives it.
pub(super) const LIBRARY: &str = "regionLibrary";
/// The setter parameter of a written context name.
const VALUE: &str = "$v";
/// A route's handle on the library, through which it reaches each moved `let`.
const SHARED: &str = "$l";
const HEAD: &str = "export default function(regionScript){";

/// One use of a binding of the activation's scope.
pub(super) struct Use {
    pub(super) at: usize,
    pub(super) write: bool,
    shorthand: bool,
    pub(super) destructures: bool,
    callee: bool,
}

/// A top-level statement of an activation, and the bindings it may move as.
pub(super) struct Statement {
    pub(super) start: usize,
    pub(super) end: usize,
    /// Empty when the statement runs something and so stays.
    pub(super) names: Vec<String>,
    pub(super) hoisted: bool,
    /// A `let`: code on either side may write it, so a route reads it through the library.
    pub(super) live: bool,
}

/// A conditional whose first arm calls a top-level function.
pub(super) struct Dispatch {
    /// The test's text.
    pub(super) test: String,
    /// The function the first arm calls.
    pub(super) callee: String,
    /// Where the call names it.
    pub(super) at: usize,
}

/// One route module, with disjoint top-level statements in source order.
pub(super) struct Activation {
    pub(super) source: String,
    body: (usize, usize),
    pub(super) statements: Vec<Statement>,
    pub(super) bound: BTreeMap<String, Vec<Use>>,
    pub(super) globals: Vec<(String, usize)>,
    /// Each conditional that calls a top-level function as its first arm, `test?arm(…):…`.
    pub(super) dispatches: Vec<Dispatch>,
    /// The name of every binding in the module, at any depth.
    pub(super) symbols: BTreeSet<String>,
}

impl Activation {
    pub(super) fn text(&self, s: &Statement) -> &str {
        &self.source[s.start..s.end]
    }

    fn declaring(&self, name: &str) -> Option<&Statement> {
        self.statements
            .iter()
            .find(|s| s.names.iter().any(|n| n == name))
    }

    /// The uses of activation bindings that fall inside `s`.
    pub(super) fn uses_in<'a>(
        &'a self,
        s: &'a Statement,
    ) -> impl Iterator<Item = (&'a str, &'a Use)> {
        self.bound.iter().flat_map(move |(name, uses)| {
            uses.iter()
                .filter(move |u| (s.start..s.end).contains(&u.at))
                .map(move |u| (name.as_str(), u))
        })
    }
}

fn word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(at, _)| {
        let ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
        !text[..at].chars().next_back().is_some_and(ident)
            && !text[at + word.len()..].chars().next().is_some_and(ident)
    })
}

/// Whether evaluating `e` runs nothing and reads no binding: a function, a literal, an empty
/// collection of a global constructor, or an array or object of those.
fn inert(e: &ast::Expression, source: &str, bound: &BTreeSet<&str>) -> bool {
    use ast::Expression as E;
    match e {
        E::FunctionExpression(_)
        | E::BooleanLiteral(_)
        | E::NullLiteral(_)
        | E::NumericLiteral(_)
        | E::StringLiteral(_)
        | E::BigIntLiteral(_)
        | E::RegExpLiteral(_) => true,
        // An arrow keeps the activation's `this` and `arguments`.
        E::ArrowFunctionExpression(f) => {
            let text = &source[f.span.start as usize..f.span.end as usize];
            !["this", "arguments", "new.target"]
                .iter()
                .any(|w| word(text, w))
        }
        E::TemplateLiteral(t) => t.expressions.is_empty(),
        E::UnaryExpression(u) => {
            matches!(u.operator, ast::UnaryOperator::UnaryNegation)
                && inert(&u.argument, source, bound)
        }
        E::NewExpression(n) => {
            matches!(&n.callee, E::Identifier(id)
                if ["Map", "Set", "WeakMap", "WeakSet"].contains(&id.name.as_str())
                    && !bound.contains(id.name.as_str()))
                && n.arguments.is_empty()
        }
        E::ArrayExpression(a) => a.elements.iter().all(|element| match element {
            ast::ArrayExpressionElement::Elision(_) => true,
            ast::ArrayExpressionElement::SpreadElement(_) => false,
            element => element
                .as_expression()
                .is_some_and(|e| inert(e, source, bound)),
        }),
        E::ObjectExpression(o) => o.properties.iter().all(|p| match p {
            ast::ObjectPropertyKind::ObjectProperty(p) => {
                !p.computed && !p.shorthand && inert(&p.value, source, bound)
            }
            ast::ObjectPropertyKind::SpreadProperty(_) => false,
        }),
        _ => false,
    }
}

/// Reads a route module (`export default function(regionScript){...}`) as the browser will.
pub(super) fn read(source: &str) -> Result<Activation, String> {
    let allocator = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&allocator, source, oxc_span::SourceType::mjs()).parse();
    if let Some(error) = parsed.diagnostics.first() {
        return Err(format!("A route module does not parse: {error:?}"));
    }
    let built = oxc_semantic::SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program);
    let semantic = built.semantic;
    let function = match parsed.program.body.as_slice() {
        [ast::Statement::ExportDefaultDeclaration(d)] => match &d.declaration {
            ast::ExportDefaultDeclarationKind::FunctionDeclaration(f) => f,
            _ => return Err("A route module exports no function".into()),
        },
        _ => return Err("A route module is not one default export".into()),
    };
    let body = function.body.as_ref().ok_or("A route module has no body")?;
    let scope = function
        .scope_id
        .get()
        .ok_or("A route module has no scope")?;
    let scoping = semantic.scoping();
    let names: BTreeSet<&str> = scoping
        .get_bindings(scope)
        .keys()
        .map(|n| n.as_str())
        .collect();
    let mut statements = Vec::with_capacity(body.statements.len());
    for statement in &body.statements {
        let span = statement.span();
        let (start, end) = (span.start as usize, span.end as usize);
        let declared = match statement {
            ast::Statement::FunctionDeclaration(f) => {
                f.id.iter().map(|id| id.name.to_string()).collect()
            }
            ast::Statement::VariableDeclaration(d)
                if matches!(
                    d.kind,
                    ast::VariableDeclarationKind::Const | ast::VariableDeclarationKind::Let
                ) =>
            {
                let live = d.kind == ast::VariableDeclarationKind::Let;
                let inert = d.declarations.iter().map(|declarator| {
                    match (&declarator.id, &declarator.init) {
                        (ast::BindingPattern::BindingIdentifier(id), init)
                            if init.as_ref().map_or(live, |e| inert(e, source, &names)) =>
                        {
                            Some(id.name.to_string())
                        }
                        _ => None,
                    }
                });
                inert.collect::<Option<Vec<_>>>().unwrap_or_default()
            }
            _ => vec![],
        };
        statements.push(Statement {
            start,
            end,
            names: declared,
            hoisted: matches!(statement, ast::Statement::FunctionDeclaration(_)),
            live: matches!(statement, ast::Statement::VariableDeclaration(d)
                if d.kind == ast::VariableDeclarationKind::Let),
        });
    }
    let nodes = semantic.nodes();
    let at = |id| {
        let node = scoping.get_reference(id).node_id();
        nodes.kind(node).span().start as usize
    };
    let mut bound = BTreeMap::new();
    for (name, &symbol) in scoping.get_bindings(scope) {
        let mut uses = vec![];
        for &id in scoping.get_resolved_reference_ids(symbol) {
            let reference = scoping.get_reference(id);
            let node = reference.node_id();
            let span = nodes.kind(node).span();
            let parent = nodes.parent_kind(node);
            uses.push(Use {
                at: span.start as usize,
                write: reference.is_write(),
                shorthand: matches!(parent, AstKind::ObjectProperty(p) if p.shorthand),
                destructures: matches!(parent, AstKind::AssignmentTargetPropertyIdentifier(_)),
                callee: matches!(parent, AstKind::CallExpression(c) if c.callee.span() == span),
            });
        }
        bound.insert(name.to_string(), uses);
    }
    let globals = scoping
        .root_unresolved_references()
        .iter()
        .flat_map(|(name, ids)| ids.iter().map(move |&id| (name.to_string(), at(id))))
        .collect();
    let mut dispatches = vec![];
    for node in nodes.iter() {
        let AstKind::ConditionalExpression(c) = node.kind() else {
            continue;
        };
        let ast::Expression::CallExpression(arm) = c.consequent.without_parentheses() else {
            continue;
        };
        let ast::Expression::Identifier(callee) = &arm.callee else {
            continue;
        };
        let top = scoping
            .get_reference(callee.reference_id())
            .symbol_id()
            .is_some_and(|symbol| scoping.symbol_scope_id(symbol) == scope);
        if top {
            let test = c.test.span();
            dispatches.push(Dispatch {
                test: source[test.start as usize..test.end as usize].to_owned(),
                callee: callee.name.to_string(),
                at: callee.span.start as usize,
            });
        }
    }
    Ok(Activation {
        source: source.to_owned(),
        body: (body.span.start as usize + 1, body.span.end as usize - 1),
        statements,
        bound,
        globals,
        dispatches,
        symbols: scoping.symbol_names().map(str::to_owned).collect(),
    })
}

/// The shared library and each route's module with what it shares removed, or `None` when
/// fewer than two routes have modules or nothing is the same in all of them. `reserved` names
/// the runtime module's own bindings, which moved code may not read as globals.
pub(super) fn share<'a>(
    modules: &BTreeMap<&'a str, String>,
    reserved: &[&str],
) -> Result<Option<(String, BTreeMap<&'a str, String>)>, String> {
    if modules.len() < 2 {
        return Ok(None);
    }
    let mut read_all = Vec::with_capacity(modules.len());
    for (route, module) in modules {
        if !module.starts_with(HEAD) {
            return Err(format!("The {route} module does not open as an activation"));
        }
        let activation = read(module)?;
        // An activation that binds or reads a name the library needs, at any depth, keeps all
        // its code: a rewritten read inside its scope would reach its binding.
        let names = [CONTEXT, LIBRARY, VALUE, SHARED];
        if names.iter().any(|name| {
            activation.symbols.contains(*name) || activation.globals.iter().any(|(g, _)| g == name)
        }) {
            return Ok(None);
        }
        read_all.push((*route, activation));
    }
    let (_, first) = &read_all[0];
    // A statement moves when every module declares its bindings with the same text, nothing
    // writes them, it destructures into no binding, and it reads the same activation bindings
    // in each.
    let reads = |a: &Activation, s: &Statement| -> Option<BTreeSet<String>> {
        let mut names = BTreeSet::new();
        for (n, u) in a.uses_in(s) {
            if u.destructures {
                return None;
            }
            names.insert(n.to_owned());
        }
        let globals = a
            .globals
            .iter()
            .filter(|(_, at)| (s.start..s.end).contains(at));
        for (global, _) in globals {
            if reserved.contains(&global.as_str())
                || [CONTEXT, LIBRARY, SHARED].contains(&global.as_str())
            {
                return None;
            }
        }
        Some(names)
    };
    let mut shared: BTreeSet<String> = BTreeSet::new();
    'candidates: for statement in &first.statements {
        let Some(name) = statement.names.first() else {
            continue;
        };
        let text = first.text(statement);
        let Some(names) = reads(first, statement) else {
            continue;
        };
        for (_, other) in &read_all {
            let Some(s) = other.declaring(name).filter(|s| other.text(s) == text) else {
                continue 'candidates;
            };
            // A route reaches a moved `let` through the library's handle: as a property it can
            // be read, written and assigned in order, but not destructured into.
            let refused = |u: &Use| match s.live {
                true => u.destructures,
                false => u.write,
            };
            let refused = s.names.iter().any(|n| other.bound[n].iter().any(refused));
            if s.names != statement.names || refused || reads(other, s) != Some(names.clone()) {
                continue 'candidates;
            }
        }
        shared.extend(statement.names.iter().cloned());
    }
    let moves = |shared: &BTreeSet<String>, s: &Statement| {
        !s.names.is_empty() && s.names.iter().all(|n| shared.contains(n))
    };
    if shared.is_empty() {
        return Ok(None);
    }
    let live: BTreeSet<&String> = first
        .statements
        .iter()
        .filter(|s| s.live && moves(&shared, s))
        .flat_map(|s| &s.names)
        .collect();
    let moved = |a: &Activation, at: usize| {
        a.statements
            .get(a.statements.partition_point(|s| s.end <= at))
            .is_some_and(|s| s.start <= at && moves(&shared, s))
    };
    // The library, in the first module's order, each read of a route binding through `$c`.
    let (mut library, mut context) = (format!("function {LIBRARY}({CONTEXT}){{"), BTreeMap::new());
    for statement in first.statements.iter().filter(|s| moves(&shared, s)) {
        let mut points: Vec<(usize, String)> = vec![];
        for (name, u) in first.uses_in(statement) {
            if shared.contains(name) {
                continue;
            }
            *context.entry(name.to_owned()).or_insert(false) |= u.write;
            points.extend(through(CONTEXT, name, u));
        }
        library.push_str(&splice(
            &first.source,
            statement.start..statement.end,
            &points,
            &[],
        ));
        if !library.ends_with([';', '}']) {
            library.push(';');
        }
    }
    // What a route uses of the library outside it: the stable names it binds once, and each
    // live name with whether it writes it.
    let used = |a: &Activation| {
        let (mut stable, mut written) = (BTreeSet::new(), BTreeMap::new());
        for name in &shared {
            for u in a.bound[name].iter().filter(|u| !moved(a, u.at)) {
                match live.contains(name) {
                    true => *written.entry(name.clone()).or_insert(false) |= u.write,
                    false => drop(stable.insert(name.clone())),
                }
            }
        }
        (stable, written)
    };
    let (mut returned, mut accessors) = (BTreeSet::new(), BTreeMap::new());
    for (_, a) in &read_all {
        let (stable, written) = used(a);
        returned.extend(stable);
        for (name, w) in written {
            *accessors.entry(name).or_insert(false) |= w;
        }
    }
    let returned: Vec<String> = returned
        .into_iter()
        .chain(accessors.iter().map(accessor))
        .collect();
    library.push_str(&format!("return{{{}}}}}", returned.join(",")));
    // A hoisted function nothing reassigns is handed as its value; anything else is read when
    // the moved code runs, since it may not be initialized yet.
    let handle = |a: &Activation| -> String {
        let fields: Vec<String> = context
            .iter()
            .map(|(name, written)| {
                let fixed = a.declaring(name).is_some_and(|s| s.hoisted)
                    && !a.bound[name].iter().any(|u| u.write);
                match fixed {
                    true => name.clone(),
                    false => accessor((name, written)),
                }
            })
            .collect();
        format!("{LIBRARY}({{{}}})", fields.join(","))
    };
    let mut split = BTreeMap::new();
    for (route, activation) in &read_all {
        let (stable, written) = used(activation);
        let names = stable.into_iter().collect::<Vec<_>>().join(",");
        let head = match (names.is_empty(), written.is_empty()) {
            (true, true) => String::new(),
            (false, true) => format!("const{{{names}}}={};", handle(activation)),
            (true, false) => format!("const {SHARED}={};", handle(activation)),
            (false, false) => format!(
                "const {SHARED}={},{{{names}}}={SHARED};",
                handle(activation)
            ),
        };
        let cuts: Vec<_> = activation
            .statements
            .iter()
            .filter(|s| moves(&shared, s))
            .map(|s| s.start..s.end)
            .collect();
        let points: Vec<_> = written
            .keys()
            .flat_map(|name| {
                activation.bound[name]
                    .iter()
                    .filter(|u| !moved(activation, u.at))
                    .flat_map(move |u| through(SHARED, name, u))
            })
            .collect();
        let body = splice(
            &activation.source,
            activation.body.0..activation.body.1,
            &points,
            &cuts,
        );
        let module = format!("export default function(regionScript,{LIBRARY}){{{head}{body}}}");
        let kept = activation.statements.len() + usize::from(!head.is_empty()) - cuts.len();
        if read(&module)?.statements.len() != kept {
            return Err(format!(
                "The {route} module's statements merge without the library"
            ));
        }
        split.insert(*route, module);
    }
    read(&format!("export default function(){{{library}}}"))?;
    Ok(Some((library, split)))
}

/// The text of each top-level statement of a route module's activation.
#[cfg(test)]
pub(super) fn statement_texts(module: &str) -> Result<Vec<String>, String> {
    let activation = read(module)?;
    let texts = activation
        .statements
        .iter()
        .map(|s| activation.text(s).to_owned());
    Ok(texts.collect())
}

/// What reads `name` through `handle` at a use, inserted around it. A call through a handle
/// keeps the plain call's `this`.
pub(super) fn through(handle: &str, name: &str, u: &Use) -> Vec<(usize, String)> {
    match (u.shorthand, u.callee) {
        (true, _) => vec![(u.at, format!("{name}:{handle}."))],
        (false, true) => vec![
            (u.at, format!("(0,{handle}.")),
            (u.at + name.len(), ")".to_owned()),
        ],
        (false, false) => vec![(u.at, format!("{handle}."))],
    }
}

/// A getter for `name`, and a setter when it is written.
pub(super) fn accessor((name, written): (&String, &bool)) -> String {
    match written {
        true => format!("get {name}(){{return {name}}},set {name}({VALUE}){{{name}={VALUE}}}"),
        false => format!("get {name}(){{return {name}}}"),
    }
}

/// `source[range]` with each prefix inserted at its point and each cut removed.
pub(super) fn splice(
    source: &str,
    range: std::ops::Range<usize>,
    points: &[(usize, String)],
    cuts: &[std::ops::Range<usize>],
) -> String {
    let mut edits: Vec<(usize, usize, &str)> = points
        .iter()
        .map(|(at, p)| (*at, *at, p.as_str()))
        .collect();
    edits.extend(cuts.iter().map(|cut| (cut.start, cut.end, "")));
    edits.sort();
    let (mut text, mut at) = (String::with_capacity(range.len()), range.start);
    for (start, end, insert) in edits {
        text.push_str(&source[at..start]);
        text.push_str(insert);
        at = end;
    }
    text.push_str(&source[at..range.end]);
    text
}
