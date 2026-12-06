//! Compiler-owned navigation and refusal hints over the authored source.
//! @ref LLP 1035.005 D2 — JSON queries before an editor protocol; LLP 1006 §3 — diagnostics.

use crate::{
    sources::{self, Sources},
    CompileError,
};
use contract_syntax::scope::Kind;
use contract_syntax::*;
use contract_types::{Ref, Scope, Ty, Types};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    path::Path,
};

mod elements;
mod hints;
mod partial;
mod types;
use elements::Element;
pub(crate) use hints::authored_action_hint;

/// A component's members, in the namespace its expressions read.
const MEMBERS: [&str; 7] = [
    "prop", "inject", "state", "derive", "resource", "mutation", "action",
];

struct Definition {
    kind: &'static str,
    name: String,
    span: Span,
    component: Option<String>,
    owner: Option<String>,
    /// An action's inferred effects, in its component's slot order
    /// (LLP 1035.005.000 D1): what `writes` used to restate.
    writes: Option<Vec<String>>,
    /// Its type as TypeScript, when the checker gives it one.
    ty: Option<String>,
}
struct Reference {
    span: Span,
    to: usize,
}
type Names = BTreeMap<String, usize>;
type Owners = BTreeMap<String, Names>;
/// A shape's body, and its alias when it has one, by its name and the source
/// read alone that declares it.
type Shapes = BTreeMap<(Option<u32>, String), (Option<String>, String)>;
#[derive(Default)]
struct Graph {
    definitions: Vec<Definition>,
    references: Vec<Reference>,
    elements: Vec<Element>,
    // Nested namespace keys let queries borrow names instead of allocating
    // temporary component/owner/name Strings for every lookup.
    index: BTreeMap<&'static str, BTreeMap<String, Owners>>,
    ids: BTreeMap<String, Vec<usize>>,
    /// Definitions that share their namespace and name with another, which
    /// only a refused program has: no reference to one is resolved.
    ambiguous: BTreeSet<usize>,
    /// What the syntax refused: a reference spelled as one in its scope may
    /// mean it, so it gets no edge.
    hidden: Vec<partial::Shadow>,
    /// Whether to gather what only an editor reads (`symbols --editor`):
    /// each definition's `type`, the `shapes` those name, and `elements`.
    editor: bool,
    /// Each shape a definition's type names, with its body.
    shapes: Shapes,
    /// The one source being read, when each is read on its own: two of them
    /// may declare different shapes of one name.
    alone: Option<u32>,
}
impl Graph {
    fn define(
        &mut self,
        kind: &'static str,
        name: &str,
        span: Span,
        component: Option<&str>,
        owner: Option<&str>,
    ) -> usize {
        let index = self.definitions.len();
        // Locals use the lexical stack; IDs use the multi-target index below.
        // testId/provide are declarations only. All stay in navigation output,
        // without unused entries in the named-declaration lookup index.
        if !matches!(kind, "local" | "parameter" | "id" | "testId" | "provide") {
            let names = (self.index.entry(kind).or_default())
                .entry(component.unwrap_or("").into())
                .or_default()
                .entry(owner.unwrap_or("").into())
                .or_default();
            if let Some(first) = names.insert(name.into(), index) {
                self.ambiguous.extend([first, index]);
            }
        }
        self.definitions.push(Definition {
            kind,
            name: name.into(),
            span,
            component: component.map(str::to_owned),
            owner: owner.map(str::to_owned),
            writes: None,
            ty: None,
        });
        if kind == "id" {
            self.ids.entry(name.into()).or_default().push(index);
        }
        index
    }
    fn find(
        &self,
        kind: &'static str,
        name: &str,
        component: Option<&str>,
        owner: Option<&str>,
    ) -> Option<usize> {
        self.unique(&[kind], name, component, owner)
    }
    /// The one definition of `name` among `kinds`, or none when there is
    /// none or more than one.
    fn unique(
        &self,
        kinds: &[&'static str],
        name: &str,
        component: Option<&str>,
        owner: Option<&str>,
    ) -> Option<usize> {
        let mut found = kinds.iter().filter_map(|kind| {
            self.index
                .get(kind)?
                .get(component.unwrap_or(""))?
                .get(owner.unwrap_or(""))?
                .get(name)
                .copied()
        });
        let first = found.next()?;
        (found.next().is_none() && !self.ambiguous.contains(&first)).then_some(first)
    }
    fn refer(&mut self, span: Span, to: usize) {
        let target = &self.definitions[to];
        if span != target.span && !self.hidden.iter().any(|h| h.hides(span, target)) {
            self.references.push(Reference { span, to });
        }
    }
    fn source(&mut self, name: &str, span: Span) {
        let to = self
            .find("source", name, None, None)
            .unwrap_or_else(|| self.define("source", name, span, None, None));
        self.refer(span, to);
    }
    fn id(&mut self, name: &str, span: Span) {
        // An authored ID can appear in more than one component. Report all
        // matching declarations rather than inventing a unique runtime target.
        if let Some(ids) = self.ids.get(name).cloned() {
            for to in ids {
                self.refer(span, to);
            }
        }
    }
    fn json(&self, sources: &Sources, name: Option<&str>, errors: &[CompileError]) -> String {
        // Emit the existing graph directly, without cloning every name and
        // filename into a second tree of JSON objects.
        let mut out = Vec::with_capacity(if name.is_some() {
            0
        } else {
            (self.definitions.len() + self.references.len()) * 128
        });
        let mut selected = name.map(|_| vec![None; self.definitions.len()]);
        out.extend_from_slice(b"{\"definitions\":[");
        let mut count = 0;
        for (i, definition) in self.definitions.iter().enumerate() {
            if name.is_some_and(|name| definition.name != name) {
                continue;
            }
            if let Some(selected) = &mut selected {
                selected[i] = Some(count);
            }
            if count != 0 {
                out.push(b',');
            }
            write_symbol(&mut out, sources, definition, definition.span, None);
            count += 1;
        }
        // Elements name no declaration, so a `name` query has none.
        if self.editor && name.is_none() {
            out.extend_from_slice(b"],\"elements\":[");
            elements::write(&mut out, sources, &self.elements);
        }
        out.extend_from_slice(b"],\"references\":[");
        count = 0;
        for reference in &self.references {
            let to = match &selected {
                Some(selected) => match selected[reference.to] {
                    Some(to) => to,
                    None => continue,
                },
                None => reference.to,
            };
            if count != 0 {
                out.push(b',');
            }
            write_symbol(
                &mut out,
                sources,
                &self.definitions[reference.to],
                reference.span,
                Some(to),
            );
            count += 1;
        }
        out.push(b']');
        if self.editor {
            types::write(&mut out, sources, &self.shapes);
        }
        close(out, errors)
    }
}

/// The JSON object begun in `out`, with `errors` when there are any.
fn close(mut out: Vec<u8>, errors: &[CompileError]) -> String {
    if !errors.is_empty() {
        out.extend_from_slice(b",\"errors\":[");
        for (i, error) in errors.iter().enumerate() {
            if i != 0 {
                out.push(b',');
            }
            out.extend_from_slice(error.to_json().as_bytes());
        }
        out.push(b']');
    }
    out.push(b'}');
    String::from_utf8(out).expect("JSON serialization is UTF-8")
}

fn write_symbol(
    out: &mut Vec<u8>,
    sources: &Sources,
    definition: &Definition,
    span: Span,
    to: Option<usize>,
) {
    // Keep the previous sorted property order as well as its optional fields.
    write!(out, "{{\"col\":{}", span.col).unwrap();
    if to.is_none() {
        if let Some(component) = &definition.component {
            out.extend_from_slice(b",\"component\":");
            quote(out, component);
        }
    }
    write!(out, ",\"end_col\":{},\"file\":", span.end_col).unwrap();
    quote(out, &sources.path(span).to_string_lossy());
    out.extend_from_slice(b",\"kind\":");
    quote(out, definition.kind);
    write!(out, ",\"line\":{},\"name\":", span.line).unwrap();
    quote(out, &definition.name);
    if let Some(to) = to {
        write!(out, ",\"to\":{to}").unwrap();
    } else if let Some(owner) = &definition.owner {
        out.extend_from_slice(b",\"owner\":");
        quote(out, owner);
    }
    if let (None, Some(ty)) = (to, &definition.ty) {
        out.extend_from_slice(b",\"type\":");
        quote(out, ty);
    }
    if let (None, Some(writes)) = (to, &definition.writes) {
        out.extend_from_slice(b",\"writes\":[");
        for (i, name) in writes.iter().enumerate() {
            if i != 0 {
                out.push(b',');
            }
            quote(out, name);
        }
        out.push(b']');
    }
    out.push(b'}');
}

fn quote(out: &mut Vec<u8>, value: &str) {
    serde_json::to_writer(out, value).expect("writing JSON into a Vec cannot fail");
}

/// What [`symbols_json`] found in a program it refused.
#[derive(Debug)]
pub struct PartialSymbols {
    /// The JSON, with `errors` after `references`.
    pub json: String,
    /// The refusals of loading, the syntax and the type check, in `build`'s
    /// order.
    pub errors: Vec<CompileError>,
}

/// Definitions and references as JSON, with exact original byte ranges.
/// Uses the build's import policy and type checker. No plan or bake is produced.
/// Local bindings, parameters and shape fields are included; built-in names have
/// no authored definition. Repeated ID declarations produce multiple edges.
/// `name` selects every exact matching declaration and its references, with `to`
/// indices local to that response. Validation still covers the whole source graph.
///
/// A refused program still gives the symbols of what parsed, and no action
/// carries `writes`. A declaration the syntax refused is absent, as is every
/// reference in its scope spelled as its name; so is a reference to a name
/// declared twice in one namespace. When the type check refused, a reference
/// that needs an inferred type (a field read through a value, an action
/// value called) has no edge, nor does one to a shape or function the check
/// refused. When loading stops, each file that parsed is read on its own.
pub fn symbols_json(path: &Path, name: Option<&str>) -> Result<String, PartialSymbols> {
    symbols(path, name, false)
}

/// [`symbols_json`] with what an editor reads (`symbols --editor`): each
/// definition's `type`, the `shapes` those name and, without `name`, each
/// view element (`elements`).
pub fn editor_symbols_json(path: &Path, name: Option<&str>) -> Result<String, PartialSymbols> {
    symbols(path, name, true)
}

fn symbols(path: &Path, name: Option<&str>, editor: bool) -> Result<String, PartialSymbols> {
    let nothing = |errors: Vec<CompileError>| PartialSymbols {
        json: close(
            match (editor, name) {
                (false, _) => b"{\"definitions\":[],\"references\":[]".to_vec(),
                (true, Some(_)) => b"{\"definitions\":[],\"references\":[],\"shapes\":[]".to_vec(),
                (true, None) => {
                    b"{\"definitions\":[],\"elements\":[],\"references\":[],\"shapes\":[]".to_vec()
                }
            },
            &errors,
        ),
        errors,
    };
    let unreadable = |e: std::io::Error| {
        nothing(vec![CompileError {
            pass: "use",
            id: "contract-use-unreadable".into(),
            message: e.to_string(),
            span: Span::default(),
            file: Some(path.into()),
            related: Box::new([]),
        }])
    };
    // The text `with_contract_texts` holds for the file (an editor's unsaved
    // buffer, `symbols --stdin`), else the file's.
    let src = sources::contract_text(path)
        .map_or_else(|| std::fs::read_to_string(path), Ok)
        .map_err(unreadable)?;
    let root = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()
        .map_err(unreadable)?;
    // As the build does, the passes after the syntax check what parsed.
    // Refused tables are reported by the check; recovery reads without them.
    let strings = crate::strings::load(&root, path);
    let tables = strings.as_ref().ok().cloned().flatten();
    let mut refused = sources::Refused::default();
    let (file, sources) = match sources::load_partial(path, &src, &root, &mut refused) {
        Ok(loaded) => loaded,
        Err(all) => {
            let errors = refused.join::<()>(Err(all)).unwrap_err();
            let sources = sources::read_all(path, &src, &root);
            let json =
                partial::file_by_file(&sources, &tables, editor).json(&sources, name, &errors);
            return Err(PartialSymbols { json, errors });
        }
    };
    let checked = strings.and_then(|strings| {
        let typed = if file.components.is_empty() {
            contract_types::check_declarations(&file, strings)
                .map_err(|e| vec![e])
                .and_then(|shapes| match &shapes.refused[..] {
                    [] => Ok((shapes, Vec::new(), None)),
                    refused => Err(refused.to_vec()),
                })
                .map_err(|all| all.into_iter().map(|e| sources.resolve(e.into())))
                .map_err(Vec::from_iter)
        } else {
            contract_types::check_all(&file, false, contract_lower::tags::style, strings)
                .map(|c| (c.types.shapes, c.types.components, Some(c.expanded)))
                .map_err(|all| {
                    (all.into_iter().take(crate::MAX_DIAGNOSTICS))
                        .map(|e| sources.resolve(authored_action_hint(&file, e.into())))
                        .collect()
                })
        };
        // A target without the port refuses the collection whatever else is refused.
        let port = contract_lower::check_collection_port(&file);
        match (typed, port) {
            (Ok(typed), Ok(())) => Ok(typed),
            (typed, port) => Err((typed.err().into_iter().flatten())
                .chain(port.err().map(|e| sources.resolve(e.into())))
                .collect()),
        }
    });
    let typed = checked.is_ok();
    let mut left_out = Vec::new();
    let ((shapes, components, expanded), errors) = match checked {
        Ok(checked) => (checked, refused.join(Ok(())).err().unwrap_or_default()),
        // A refused check's inferences may be wrong where it refused; its
        // declarations' types are checked before anything is inferred.
        Err(all) => {
            let (shapes, out) = partial::declared(&file, &tables);
            left_out = out;
            (
                (shapes, Vec::new(), None),
                refused.join::<()>(Err(all)).unwrap_err(),
            )
        }
    };
    let types = Types { shapes, components };
    let aliases = types::aliases(&types.shapes, editor);
    let mut r = Resolver {
        file: &file,
        types: &types,
        aliases: &aliases,
        typed,
        left_out,
        whole: errors.is_empty(),
        graph: Graph {
            hidden: partial::shadows(&file, &refused.hidden),
            editor,
            ..Graph::default()
        },
        members: None,
        component: None,
        scope: Scope::default(),
        locals: Vec::new(),
        synth_pats: Vec::new(),
        owner: None,
    };
    r.declarations();
    for import in &sources.imports {
        let kinds: &[&str] = match import.kind {
            Kind::Component => &["component"],
            Kind::Call => &["shape", "enum", "fn"],
            Kind::Style => &["style"],
            Kind::Decoration => &["decoration"],
            Kind::Atom => &["atom"],
            Kind::Keyframes => &["keyframes"],
            Kind::Timeline => &["timeline"],
        };
        if let Some(to) = r.graph.unique(kinds, &import.name, None, None) {
            r.graph.refer(import.span, to);
        }
    }
    if !sources.file_imports.is_empty() {
        let mut module_defs: BTreeMap<usize, usize> = BTreeMap::new();
        for &(alias_span, target_unit) in &sources.file_imports {
            let to = *module_defs.entry(target_unit).or_insert_with(|| {
                let target_name = sources.paths()[target_unit]
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("module");
                r.graph.define(
                    "module",
                    target_name,
                    Span::at(1, 1, 1, target_unit as u32),
                    None,
                    None,
                )
            });
            r.graph.refer(alias_span, to);
        }
    }
    r.file(expanded.as_ref().map(|e| &e.root));
    let json = r.graph.json(&sources, name, &errors);
    match errors.is_empty() {
        true => Ok(json),
        false => Err(PartialSymbols { json, errors }),
    }
}

struct Resolver<'a> {
    file: &'a File,
    types: &'a Types,
    /// The name TypeScript knows a shape by, when not its own (`--editor`).
    aliases: &'a types::Aliases,
    /// Whether the type check accepted the program: `types` holds only its
    /// declarations' otherwise.
    typed: bool,
    /// Where each shape or function the check left out is declared: `types`
    /// holds another declaration of its name, or none.
    left_out: Vec<Span>,
    /// Whether nothing was refused.
    whole: bool,
    /// The component that is a members file's block, read on its own.
    members: Option<usize>,
    graph: Graph,
    component: Option<&'a Component>,
    scope: Scope,
    locals: Vec<(String, usize)>,
    synth_pats: Vec<(String, RecordPat)>,
    owner: Option<String>,
}
impl<'a> Resolver<'a> {
    fn declarations(&mut self) {
        let names = &self.file.names;
        // An action writes what the actions it calls write (LLP 1089 D5):
        // its effects are read with its component's calls expanded. A prop
        // or inject call writes another component's slots, which no slot
        // of this one is.
        let (called, _) = contract_syntax::inline::calls::expand_file(self.file);
        for font in &self.file.fonts {
            self.graph
                .define("font", &font.name, names.name(font.span), None, None);
        }
        for shape in &self.file.shapes {
            let at = self
                .graph
                .define("shape", &shape.name, names.name(shape.span), None, None);
            let checked = !self.left_out.contains(&shape.span);
            if checked {
                self.graph.definitions[at].ty = self.shape_typescript(&shape.name);
            }
            for field in &shape.fields {
                let at =
                    (self.graph).define("field", &field.name, field.span, None, Some(&shape.name));
                let types = self.types;
                let ty = (types.shapes.field(&shape.name, &field.name)).filter(|_| checked);
                self.graph.definitions[at].ty = ty.and_then(|(_, ty)| self.typescript(ty, None));
            }
        }
        for decl in &self.file.enums {
            self.graph
                .define("enum", &decl.name, names.name(decl.span), None, None);
        }
        for style in &self.file.styles {
            self.graph
                .define("style", &style.name, names.name(style.span), None, None);
        }
        for decoration in &self.file.decorations {
            self.graph.define(
                "decoration",
                &decoration.name,
                names.name(decoration.span),
                None,
                None,
            );
        }
        for atom in &self.file.atoms {
            self.graph
                .define("atom", &atom.name, names.name(atom.span), None, None);
        }
        for keyframes in &self.file.keyframes {
            self.graph.define(
                "keyframes",
                &keyframes.name,
                names.name(keyframes.span),
                None,
                None,
            );
        }
        for timeline in &self.file.timelines {
            self.graph.define(
                "timeline",
                &timeline.name,
                names.name(timeline.span),
                None,
                None,
            );
        }
        for f in &self.file.fns {
            let at = self
                .graph
                .define("fn", &f.name, names.name(f.span), None, None);
            if !self.left_out.contains(&f.span) {
                self.graph.definitions[at].ty = self.fn_typescript(&f.name, &f.params);
            }
        }
        for (ci, c) in self.file.components.iter().enumerate() {
            if self.members != Some(ci) {
                self.graph
                    .define("component", &c.name, names.name(c.span), None, None);
            }
            let cn = Some(c.name.as_str());
            for (kind, params) in [("prop", &c.props), ("inject", &c.injects)] {
                for p in params {
                    self.graph.define(kind, &p.name, p.span, cn, None);
                }
            }
            for (kind, bindings) in [("state", &c.states), ("derive", &c.derives)] {
                for b in bindings {
                    self.graph
                        .define(kind, &b.name, names.name(b.span), cn, None);
                }
            }
            for resource in &c.resources {
                self.graph.define(
                    "resource",
                    &resource.name,
                    names.name(resource.span),
                    cn,
                    None,
                );
            }
            for mutation in &c.mutations {
                self.graph.define(
                    "mutation",
                    &mutation.name,
                    names.name(mutation.span),
                    cn,
                    None,
                );
            }
            let router = self.file.routes.as_ref().filter(|_| ci == 0);
            let slots: Vec<&str> = router
                .map(|r| r.slot.as_str())
                .into_iter()
                .chain(c.states.iter().map(|s| s.name.as_str()))
                .chain(c.mutations.iter().map(|m| m.name.as_str()))
                .collect();
            for (ai, action) in c.actions.iter().enumerate() {
                let at =
                    self.graph
                        .define("action", &action.name, names.name(action.span), cn, None);
                // What a refused line wrote is not among its effects.
                if !self.whole {
                    continue;
                }
                let effects = called.components[ci].actions[ai].effects();
                let writes = slots
                    .iter()
                    .filter(|slot| effects.iter().any(|e| e.target == **slot))
                    .map(|slot| (*slot).to_owned())
                    .collect();
                self.graph.definitions[at].writes = Some(writes);
            }
            for task in &c.tasks {
                self.graph
                    .define("task", &task.name, names.name(task.span), cn, None);
            }
            self.ids(&c.view, &c.name);
        }
        if let Some(routes) = &self.file.routes {
            // A file of routes and no component is refused, and still read.
            if let Some(first) = self.file.components.first() {
                let span = names.name(routes.span);
                (self.graph).define("state", &routes.slot, span, Some(&first.name), None);
            }
            for route in &routes.rows {
                self.graph
                    .define("route", &route.name, names.name(route.span), None, None);
            }
        }
    }
    fn ids(&mut self, nodes: &[Node], component: &str) {
        for node in nodes {
            match node {
                Node::Element {
                    attrs, children, ..
                } => {
                    for a in attrs {
                        if let ("id" | "testId", Expr::Str(id, span)) = (a.name.as_str(), &a.value)
                        {
                            self.graph.define(
                                if a.name == "id" { "id" } else { "testId" },
                                id,
                                *span,
                                Some(component),
                                None,
                            );
                        }
                    }
                    self.ids(children, component);
                }
                node => {
                    for list in node.child_lists() {
                        self.ids(list, component);
                    }
                }
            }
        }
    }
    fn refer(
        &mut self,
        kind: &'static str,
        name: &str,
        span: Span,
        component: Option<&str>,
        owner: Option<&str>,
    ) {
        if let Some(to) = self.graph.find(kind, name, component, owner) {
            self.graph.refer(span, to);
        }
    }
    fn name(&mut self, name: &str, span: Span) {
        if let Some((_, to)) = self.locals.iter().rev().find(|(n, _)| n == name) {
            self.graph.refer(span, *to);
            return;
        }
        self.target(&MEMBERS, name, span);
    }
    /// The member of `kinds` named `name`, when no other member of the
    /// component has the name.
    fn target(&mut self, kinds: &[&'static str], name: &str, span: Span) {
        if let Some(c) = self.component {
            if let Some(to) = self.graph.unique(&MEMBERS, name, Some(&c.name), None) {
                if kinds.contains(&self.graph.definitions[to].kind) {
                    self.graph.refer(span, to);
                }
            }
        }
    }
    /// A call's `kind` of callee, when no other shape or `fn` has the name.
    fn callee(&mut self, kind: &str, name: &str, span: Span) -> bool {
        let to = self.graph.unique(&["shape", "fn"], name, None, None);
        let found = to.filter(|&to| self.graph.definitions[to].kind == kind);
        if let Some(to) = found {
            self.graph.refer(span, to);
        }
        found.is_some()
    }
    fn local(&mut self, kind: &'static str, name: &str, span: Span, ty: Ty) {
        let to = self.graph.define(
            kind,
            name,
            span,
            self.component.map(|c| c.name.as_str()),
            self.owner.as_deref(),
        );
        self.graph.definitions[to].ty = self.typescript(&ty, None);
        self.locals.push((name.into(), to));
        self.scope.push(vec![(name.into(), Ref::Local(0), ty)]);
    }
    fn pop_local(&mut self) {
        self.locals.pop();
        self.scope.pop();
    }

    fn define_pat_locals(&mut self, synth: &str, pat: &RecordPat, target_ty: &Ty) -> usize {
        self.scope
            .push(vec![(synth.to_owned(), Ref::Local(0), target_ty.clone())]);
        let mut count = 0;
        for (local_name, bspan, chain) in pat.bound_paths() {
            let mut cur = target_ty.clone();
            for (fname, _) in &chain {
                cur = match cur {
                    Ty::Record(ref shape) => self
                        .types
                        .shapes
                        .field(shape, fname)
                        .map(|(_, t)| t.clone())
                        .unwrap_or(Ty::Unknown),
                    Ty::MapEntry(k, _) if fname == "key" => *k,
                    Ty::MapEntry(_, v) if fname == "value" => *v,
                    _ => Ty::Unknown,
                };
            }
            self.local("local", &local_name, bspan, cur);
            count += 1;
        }
        self.synth_pats.push((synth.to_owned(), pat.clone()));
        count
    }

    fn pop_pat_locals(&mut self, count: usize) {
        self.synth_pats.pop();
        for _ in 0..count {
            self.pop_local();
        }
        self.scope.pop();
    }

    fn synth_pat_ref(&self, expr: &Expr) -> Option<(&str, Span)> {
        let mut chain = Vec::new();
        let mut cur = expr;
        let span = expr.span();
        while let Expr::Member(base, field, _) = cur {
            chain.push(field.as_str());
            cur = base;
        }
        let Expr::Ident(root, _) = cur else {
            return None;
        };
        if chain.is_empty() {
            return None;
        }
        chain.reverse();
        let (_, pat) = self.synth_pats.iter().rev().find(|(s, _)| s == root)?;
        let (local, _) = pat.find_chain(&chain)?;
        Some((local, span))
    }
    fn ty(&mut self, ty: &TypeExpr) {
        match ty {
            TypeExpr::Named(name, span) => {
                if matches!(self.types.shapes.resolve(ty), Ok(Ty::Record(ref shape)) if shape == name)
                {
                    self.refer("shape", name, *span, None, None);
                } else if self.graph.find("enum", name, None, None).is_some() {
                    self.refer("enum", name, *span, None, None);
                }
            }
            TypeExpr::Enum(..) | TypeExpr::Id(..) => {}
            TypeExpr::List(inner, _)
            | TypeExpr::Option(inner, _)
            | TypeExpr::BoundedList(inner, _, _)
            | TypeExpr::Set(inner, _) => self.ty(inner),
            TypeExpr::Map(k, v, _) => {
                self.ty(k);
                self.ty(v);
            }
        }
    }
    fn infer(&self, expr: &Expr) -> Ty {
        if !self.typed {
            return Ty::Unknown;
        }
        contract_types::infer(expr, &self.scope, &self.types.shapes).unwrap_or(Ty::Unknown)
    }
    fn file(&mut self, expanded_root: Option<&Component>) {
        for style in &self.file.styles {
            for attr in style.attrs.iter().filter(|a| a.name == "font-family") {
                self.attr(attr);
            }
        }
        for shape in &self.file.shapes {
            for field in &shape.fields {
                self.ty(&field.ty);
            }
        }
        for f in &self.file.fns {
            self.owner = Some(f.name.clone());
            for p in &f.params {
                // Unchecked, a parameter may lack a type or name no shape.
                let mut resolved = Ty::Unknown;
                if let Some(ty) = &p.ty {
                    self.ty(ty);
                    resolved = self.types.shapes.resolve(ty).unwrap_or(Ty::Unknown);
                }
                self.local("parameter", &p.name, p.span, resolved);
            }
            self.ty(&f.ret);
            self.expr(&f.body);
            for _ in &f.params {
                self.pop_local();
            }
            self.owner = None;
        }
        for (ci, c) in self.file.components.iter().enumerate() {
            self.component = Some(c);
            self.scope = match self.typed {
                true => self.types.component_scope(
                    if ci == 0 {
                        expanded_root.expect("component present")
                    } else {
                        c
                    },
                    &self.types.components[ci],
                ),
                false => Scope::default(),
            };
            if self.typed && self.graph.editor {
                self.member_types(c, ci == 0);
            }
            for p in c.props.iter().chain(&c.injects) {
                if let Some(ty) = &p.ty {
                    self.ty(ty);
                }
            }
            for b in c.states.iter().chain(&c.derives) {
                self.expr(&b.expr);
            }
            for r in &c.resources {
                self.graph
                    .source(&r.source, self.file.names.sources[&r.span]);
                for arg in &r.args {
                    self.expr(arg);
                }
                // `empty(…)` is the compiler's constant, not a source
                // (LLP 1054.000.002 D2).
                if let Some(p) = r
                    .placeholder
                    .as_ref()
                    .filter(|p| p.source != contract_types::placeholder::EMPTY)
                {
                    self.graph
                        .source(&p.source, self.file.names.sources[&p.span]);
                    for arg in &p.args {
                        self.expr(arg);
                    }
                }
                self.ty(&r.shape);
            }
            for m in &c.mutations {
                self.ty(&m.shape);
                if let Some((name, span)) = &m.then {
                    self.name(name, self.file.names.name(*span));
                }
            }
            for (ai, a) in c.actions.iter().enumerate() {
                self.owner = Some(a.name.clone());
                for (pi, p) in a.params.iter().enumerate() {
                    if let Some(ty) = &p.ty {
                        self.ty(ty);
                    }
                    let ty = match self.typed {
                        true => self.types.components[ci].actions[ai][pi].clone(),
                        false => Ty::Unknown,
                    };
                    self.local("parameter", &p.name, p.span, ty);
                }
                // Geometry reads type-check only in an action (LLP 1051.000 D2).
                self.scope.enter_action();
                self.stmts(&a.body);
                self.scope.leave_action();
                for _ in &a.params {
                    self.pop_local();
                }
                self.owner = None;
            }
            for t in &c.tasks {
                self.expr(&t.timer.0);
                for e in t.gate.iter().chain(&t.key) {
                    self.expr(e);
                }
                self.name(&t.timer.1, self.file.names.name(t.timer.2));
            }
            // A provided name is a declaration; its value reads the
            // component's scope (a bare name reads the name it spells).
            for b in &c.provides {
                self.graph
                    .define("provide", &b.name, b.span, Some(c.name.as_str()), None);
                self.expr(&b.expr);
            }
            self.nodes(&c.view);
        }
        self.component = None;
    }
    fn stmts(&mut self, stmts: &[Stmt]) {
        let mut lets = 0;
        let mut synth_scopes = 0;
        for stmt in stmts {
            match stmt {
                // A `let` reads as a local through the rest of its block
                // (LLP 1035.005.000 D2).
                Stmt::Let {
                    name,
                    expr,
                    pat,
                    span,
                } => {
                    self.expr(expr);
                    let ty = self.infer(expr);
                    if pat.is_some() {
                        self.scope.push(vec![(name.clone(), Ref::Local(0), ty)]);
                        synth_scopes += 1;
                    } else {
                        self.local("local", name, *span, ty);
                        lets += 1;
                    }
                }
                Stmt::Assign { target, expr, span } => {
                    let span = Span::at(
                        span.line,
                        span.col,
                        span.col + target.len() as u32,
                        span.source_id,
                    );
                    self.target(&["state", "mutation"], target, span);
                    self.expr(expr);
                }
                Stmt::Command { name, args, span } => {
                    if let ("focus" | "blur", [Expr::Str(id, span)]) =
                        (name.as_str(), args.as_slice())
                    {
                        self.graph.id(id, *span);
                    }
                    // A call of an action, an action prop or an inject (LLP
                    // 1089 D1) refers to it; a host command keeps its name.
                    if !contract_syntax::HOST_COMMANDS.contains(&name.as_str()) {
                        self.name(name, self.file.names.name(*span));
                    }
                    for arg in args {
                        self.expr(arg);
                    }
                }
                // Expansion's, never an authored tree's: the callee, and the
                // caller's arguments. Its body is the callee's own.
                Stmt::Call {
                    action, args, span, ..
                } => {
                    self.name(action, self.file.names.name(*span));
                    for arg in args {
                        self.expr(arg);
                    }
                }
                Stmt::Send {
                    target,
                    source,
                    args,
                    span,
                } => {
                    self.target(&["mutation"], target, self.file.names.name(*span));
                    self.graph.source(source, self.file.names.sources[span]);
                    for arg in args {
                        self.expr(arg);
                    }
                }
                Stmt::Refresh { target, span } => {
                    self.target(&["resource"], target, self.file.names.name(*span))
                }
                Stmt::If {
                    cond,
                    then,
                    otherwise,
                    ..
                } => {
                    self.expr(cond);
                    self.stmts(then);
                    self.stmts(otherwise);
                }
                Stmt::Match {
                    subject,
                    some,
                    none,
                    span,
                } => {
                    self.expr(subject);
                    let ty = match self.infer(subject) {
                        Ty::Option(t) => *t,
                        _ => Ty::Unknown,
                    };
                    self.local("local", &some.0, self.file.names.name(*span), ty);
                    self.stmts(&some.1);
                    self.pop_local();
                    self.stmts(none);
                }
            }
        }
        for _ in 0..lets {
            self.pop_local();
        }
        for _ in 0..synth_scopes {
            self.scope.pop();
        }
    }
    fn nodes(&mut self, nodes: &[Node]) {
        for node in nodes {
            match node {
                Node::Element {
                    tag,
                    positional,
                    attrs,
                    children,
                    span,
                    ..
                } => {
                    self.element(tag, *span, attrs);
                    for p in positional {
                        self.expr(p);
                    }
                    for a in attrs {
                        self.attr(a);
                    }
                    self.nodes(children);
                }
                Node::Use {
                    name,
                    args,
                    children,
                    span,
                } => {
                    self.refer("component", name, *span, None, None);
                    for a in args {
                        self.refer("prop", &a.name, a.span, Some(name), None);
                        self.expr(&a.value);
                    }
                    self.nodes(children);
                }
                Node::Children { .. } => {}
                Node::When {
                    cond,
                    then,
                    otherwise,
                    ..
                } => {
                    self.expr(cond);
                    self.nodes(then);
                    self.nodes(otherwise);
                }
                Node::Each {
                    var,
                    index,
                    list,
                    key,
                    body,
                    pat,
                    span,
                    ..
                } => {
                    self.expr(list);
                    let ty = match self.infer(list) {
                        Ty::List(t) | Ty::BoundedList(t, _) => *t,
                        _ => Ty::Unknown,
                    };
                    let pat_count = if let Some(p) = pat {
                        Some(self.define_pat_locals(var, p, &ty))
                    } else {
                        self.local("local", var, self.file.names.name(*span), ty);
                        None
                    };
                    if let Some(index) = index {
                        self.local("local", index, self.file.names.name(*span), Ty::Number);
                    }
                    self.expr(key);
                    self.nodes(body);
                    if index.is_some() {
                        self.pop_local();
                    }
                    if let Some(count) = pat_count {
                        self.pop_pat_locals(count);
                    } else {
                        self.pop_local();
                    }
                }
                Node::Match {
                    subject,
                    some,
                    none,
                    pat,
                    span,
                    ..
                } => {
                    self.expr(subject);
                    let ty = match self.infer(subject) {
                        Ty::Option(t) => *t,
                        _ => Ty::Unknown,
                    };
                    let pat_count = if let Some(p) = pat {
                        Some(self.define_pat_locals(&some.0, p, &ty))
                    } else {
                        self.local("local", &some.0, self.file.names.name(*span), ty);
                        None
                    };
                    self.nodes(&some.1);
                    if let Some(count) = pat_count {
                        self.pop_pat_locals(count);
                    } else {
                        self.pop_local();
                    }
                    self.nodes(none);
                }
            }
        }
    }
    fn attr(&mut self, a: &Attr) {
        match (a.name.as_str(), &a.value) {
            ("id" | "testId", Expr::Str(..)) => {}
            ("font-family", Expr::Str(name, span)) => self.refer("font", name, *span, None, None),
            ("class", Expr::Ident(name, span)) => self.refer("style", name, *span, None, None),
            ("class", Expr::Ternary(cond, yes, no, _)) => {
                self.expr(cond);
                for side in [yes, no] {
                    if let Expr::Ident(name, span) = &**side {
                        self.refer("style", name, *span, None, None);
                    }
                }
            }
            ("style", value) if !matches!(value, Expr::Str(..)) => self.style_ref(value),
            ("animation-timeline" | "animationTimeline", Expr::Str(text, span)) => {
                if let Some(name) = text
                    .trim()
                    .strip_prefix("-exact-clock(")
                    .and_then(|rest| rest.strip_suffix(')'))
                    .map(str::trim)
                {
                    self.refer("timeline", name, *span, None, None);
                }
            }
            ("navigationBack" | "contextTarget" | "popovertarget", Expr::Str(id, span)) => {
                self.graph.id(id, *span)
            }
            (name, Expr::Call(action, args, span))
                if contract_analyze::HANDLERS.contains(&name) =>
            {
                self.name(action, *span);
                for arg in args {
                    self.expr(arg);
                }
            }
            _ => self.expr(&a.value),
        }
    }
    fn expr(&mut self, expr: &Expr) {
        match expr {
            Expr::Ident(name, span) => {
                if !name.starts_with("__item#")
                    && !name.starts_with("__d#")
                    && !name.starts_with("__p#")
                {
                    self.name(name, *span);
                }
            }
            Expr::Member(base, field, span) => {
                if let Some((local, lspan)) = self.synth_pat_ref(expr) {
                    let local = local.to_owned();
                    self.name(&local, lspan);
                    return;
                }
                self.expr(base);
                if let Ty::Record(shape) = self.infer(base) {
                    self.refer("field", field, *span, None, Some(&shape));
                }
            }
            Expr::Call(name, args, span) => {
                if contract_types::records::is_record_call(name, &self.types.shapes) {
                    // `Shape(field=…)` (LLP 1035.005.000 D3): the shape and
                    // each field it names.
                    if self.callee("shape", name, *span) {
                        for arg in args {
                            if let Expr::NamedArg(field, _, at) = arg {
                                self.refer("field", field, *at, None, Some(name));
                            }
                        }
                    }
                } else if self.types.shapes.fns.contains_key(name) {
                    self.callee("fn", name, *span);
                } else if name == "path" {
                    if let Some(Expr::Str(route, span)) = args.first() {
                        self.refer("route", route, *span, None, None);
                    }
                } else if matches!(self.infer(expr), Ty::Action(_)) {
                    self.name(name, *span);
                }
                for (i, arg) in args.iter().enumerate() {
                    match arg {
                        // A `map`/`filter` callback's item and index (LLP 1017.003).
                        Expr::Arrow {
                            params,
                            param_pats,
                            body,
                            span,
                        } if i == 1 => {
                            let item = match self.infer(&args[0]) {
                                Ty::List(t) | Ty::BoundedList(t, _) => *t,
                                _ => Ty::Unknown,
                            };
                            let mut pushed_locals = 0;
                            let mut pushed_scopes = 0;
                            for (idx, (p, t)) in params.iter().zip([item, Ty::Number]).enumerate() {
                                if param_pats.get(idx).and_then(Option::as_ref).is_some() {
                                    self.scope.push(vec![(p.clone(), Ref::Local(0), t)]);
                                    pushed_scopes += 1;
                                } else {
                                    self.local("local", p, *span, t);
                                    pushed_locals += 1;
                                }
                            }
                            self.expr(body);
                            for _ in 0..pushed_locals {
                                self.pop_local();
                            }
                            for _ in 0..pushed_scopes {
                                self.scope.pop();
                            }
                        }
                        _ => self.expr(arg),
                    }
                }
            }
            Expr::Match {
                subject,
                var,
                some,
                none,
                span,
            } => {
                self.expr(subject);
                let ty = match self.infer(subject) {
                    Ty::Option(t) => *t,
                    _ => Ty::Unknown,
                };
                self.local("local", var, self.file.names.name(*span), ty);
                self.expr(some);
                self.pop_local();
                self.expr(none);
            }
            Expr::EnumVariant {
                enum_name,
                args,
                span,
                ..
            } => {
                self.refer("enum", enum_name, *span, None, None);
                for arg in args {
                    self.expr(arg);
                }
            }
            Expr::EnumMatch { subject, arms, .. } => {
                self.expr(subject);
                for arm in arms {
                    if let Some(q) = &arm.qualifier {
                        self.refer("enum", q, arm.span, None, None);
                    }
                    for (or_qual, _) in &arm.or_variants {
                        if let Some(q) = or_qual {
                            self.refer("enum", q, arm.span, None, None);
                        }
                    }
                    for b in &arm.bindings {
                        self.local("local", b, arm.span, Ty::Unknown);
                    }
                    if let Some(guard) = &arm.guard {
                        self.expr(guard);
                    }
                    self.expr(&arm.body);
                    for _ in &arm.bindings {
                        self.pop_local();
                    }
                }
            }
            // Only expansion writes a `let`, and an arrow outside
            // `map`/`filter` is the type pass's refusal: neither binds a
            // name in an authored tree.
            _ => {
                for operand in expr.operands() {
                    self.expr(operand);
                }
            }
        }
    }

    fn style_ref(&mut self, value: &Expr) {
        match value {
            Expr::None(_) => {}
            Expr::Ident(name, span) => self.refer("style", name, *span, None, None),
            Expr::Call(name, args, span) => {
                self.refer("style", name, *span, None, None);
                for arg in args {
                    self.expr(arg);
                }
            }
            Expr::List(items, _) => {
                for item in items {
                    self.style_ref(item);
                }
            }
            Expr::Ternary(cond, yes, no, _) => {
                self.expr(cond);
                self.style_ref(yes);
                self.style_ref(no);
            }
            Expr::EnumMatch { subject, arms, .. } => {
                self.expr(subject);
                for arm in arms {
                    if let Some(q) = &arm.qualifier {
                        self.refer("enum", q, arm.span, None, None);
                    }
                    for (or_qual, _) in &arm.or_variants {
                        if let Some(q) = or_qual {
                            self.refer("enum", q, arm.span, None, None);
                        }
                    }
                    for b in &arm.bindings {
                        self.local("local", b, arm.span, Ty::Unknown);
                    }
                    if let Some(guard) = &arm.guard {
                        self.expr(guard);
                    }
                    self.style_ref(&arm.body);
                    for _ in &arm.bindings {
                        self.pop_local();
                    }
                }
            }
            other => self.expr(other),
        }
    }
}
