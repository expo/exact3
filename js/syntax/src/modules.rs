//! Build-time module requests and export resolution for a bundled graph.
use crate::{frontend, hir, lower, nesting, Analysis, Diagnostic, Mode, Options, Result, Span};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub struct Source {
    pub name: String,
    pub text: String,
}

pub struct Graph {
    pub program: hir::Module,
    pub parts: Vec<Part>,
    pub aliases: BTreeMap<hir::Id, hir::Id>,
    pub namespaces: Vec<Namespace>,
    pub prelude: Option<usize>,
}

pub struct Namespace {
    pub target: usize,
    pub binding: hir::Id,
    pub exports: Vec<(String, hir::Id)>,
}

pub struct Part {
    pub name: String,
    pub root: hir::Id,
    pub body: Vec<hir::Stmt>,
    pub asynchronous: bool,
    pub metadata: Option<hir::Id>,
    pub failure: Option<Diagnostic>,
    exports: Vec<(String, hir::Id)>,
    links: ModuleLinks,
    targets: Vec<Option<usize>>,
    origin: Option<Span>,
}
impl Part {
    pub fn dependencies(&self) -> impl Iterator<Item = usize> + '_ {
        self.links
            .requests
            .iter()
            .zip(&self.targets)
            .filter_map(|(request, &target)| {
                (request.kind == RequestKind::Static)
                    .then_some(target)
                    .flatten()
            })
    }
    pub fn target(&self, request: usize) -> Option<usize> {
        self.targets[request]
    }
}

#[derive(Default)]
pub(super) struct ModuleLinks {
    pub requests: Vec<Request>,
    pub imports: Vec<Import>,
    pub stars: Vec<usize>,
    pub asynchronous: bool,
    pub metadata: Option<hir::Id>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RequestKind {
    Static,
    Dynamic,
}

pub(super) struct Request {
    pub specifier: String,
    pub kind: RequestKind,
    pub span: Span,
    pub attributes: bool,
}

pub(super) struct Import {
    pub binding: hir::Id,
    pub name: Option<String>,
    pub request: usize,
    pub span: Span,
}

fn diagnostic(span: Span, detail: impl Into<String>) -> Vec<Diagnostic> {
    vec![Diagnostic::new("s2.resolution", detail, span)]
}

fn check_module_source(
    text: &str,
    mode: Mode,
    options: &Options,
    sem: &oxc_semantic::Semantic<'_>,
    analysis: &mut Analysis,
) -> Result<()> {
    use oxc_ast::AstKind;
    use oxc_span::GetSpan;
    if mode == Mode::TypeScript {
        for node in sem.nodes().iter() {
            let message = match node.kind() {
                        AstKind::TSEnumDeclaration(_) => "Use an object literal with as const in place of a TypeScript enum",
                        AstKind::FormalParameter(p) if p.accessibility.is_some() || p.readonly || p.r#override => "Replace the parameter property with a field and assign it in the constructor (this.x = x)",
                        _ => continue,
                    };
            return Err(vec![Diagnostic::new(
                "s2.unsupported",
                message,
                node.span().into(),
            )]);
        }
    }
    let scope = sem.scoping();
    let unresolved = scope.root_unresolved_references();
    if let Some(refs) = unresolved.get("structuredClone") {
        let probes = refs.iter().all(|id| {
            let node = scope.get_reference(*id).node_id();
            crate::profile::typeof_operand(sem.nodes().ancestor_kinds(node))
        });
        if probes {
            let bit = exact_js_vm_api::BuiltinUnit::StructuredClone as u32;
            // A computed global lookup can independently require the unit.
            // Let the profile decide it with the probe name bound locally.
            let other = if unresolved.contains_key("globalThis") {
                crate::analyze(
                    &format!("{text}\nconst structuredClone = undefined;"),
                    mode,
                    options,
                )?
                .required_units
            } else {
                0
            };
            analysis.required_units &= !bit | other;
        }
    }
    Ok(())
}

fn typescript(name: &str) -> bool {
    name.ends_with(".ts") || name.ends_with(".mts")
}

fn check_platform(sem: &oxc_semantic::Semantic<'_>, granted: u32) -> Result<()> {
    use exact_js_vm_api::platform;
    use oxc_ast::AstKind;
    use oxc_span::GetSpan;
    let mut missing = BTreeMap::new();
    for (name, refs) in sem.scoping().root_unresolved_references() {
        for id in refs {
            let reference = sem.scoping().get_reference(*id);
            if reference.flags().is_type_only() {
                continue;
            }
            let node = reference.node_id();
            let mut parents = crate::profile::expression_parents(sem.nodes().ancestor_kinds(node));
            let (name, span) = if *name == "globalThis" {
                match parents.next() {
                    Some(AstKind::StaticMemberExpression(m)) => {
                        (m.property.name.as_str(), m.property.span)
                    }
                    Some(AstKind::ComputedMemberExpression(m)) => match &m.expression {
                        oxc_ast::ast::Expression::StringLiteral(k) => (k.value.as_str(), k.span),
                        _ => continue,
                    },
                    _ => continue,
                }
            } else {
                (name.as_str(), sem.nodes().kind(node).span())
            };
            let bit = platform::unit_for_global(name);
            if let Some(fix) = platform::refused_global(name) {
                if !crate::profile::typeof_operand(parents) {
                    missing.entry(span.start).or_insert_with(|| {
                        Diagnostic::new(
                            "s2.platform-global",
                            format!("{name} is not offered. {fix}"),
                            span.into(),
                        )
                    });
                }
                continue;
            }
            if bit != 0 && granted & bit == 0 && !crate::profile::typeof_operand(parents) {
                let module = platform::MODULES
                    .iter()
                    .find(|(u, _)| *u as u32 == bit)
                    .unwrap()
                    .1;
                missing.entry(span.start).or_insert_with(|| {
                    Diagnostic::new(
                        "s2.platform-unit",
                        format!("{name} requires {module}. Grant and link that platform module"),
                        span.into(),
                    )
                });
            }
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(missing.into_values().collect())
    }
}

fn parse_part(
    name: String,
    text: &str,
    origin: Option<Span>,
    authored: bool,
    options: &Options,
    program: &mut hir::Module,
    scope_base: &mut usize,
) -> Result<Part> {
    let root = *scope_base;
    let mode = if typescript(&name) {
        Mode::TypeScript
    } else {
        Mode::Module
    };
    let (module, links, scopes) = nesting::on_large_stack(|| {
        frontend(text, mode, options, None, |p, sem, mut analysis| {
            if authored {
                check_platform(sem, options.platform_units)?;
            }
            check_module_source(text, mode, options, sem, &mut analysis)?;
            let (module, links) = lower::chunk(
                p,
                sem,
                analysis,
                program.symbols.len(),
                root,
                Some(ModuleLinks::default()),
            )?;
            Ok((module, links.unwrap(), sem.scoping().scopes_len()))
        })
    })
    .map_err(|mut errors| {
        if let Some(span) = origin {
            if let Some(error) = errors.iter().find(|e| e.code == "e6.syntax") {
                return diagnostic(span, format!("{name}: {}", error.message));
            }
            for error in &mut errors {
                error.start_offset = span.start;
                error.end_offset = span.end;
            }
        }
        errors
    })?;
    *scope_base += scopes;
    program.symbols.extend(module.symbols);
    program.analysis.required_units |= module.analysis.required_units;
    program
        .analysis
        .eval_sites
        .extend(module.analysis.eval_sites);
    Ok(Part {
        name,
        root,
        body: module.body,
        asynchronous: links.asynchronous,
        metadata: links.metadata,
        failure: None,
        exports: module.exports,
        links,
        targets: Vec::new(),
        origin,
    })
}

pub fn link(
    name: &str,
    text: &str,
    options: &Options,
    resolve: impl FnMut(&str, &str) -> Option<Source>,
) -> Result<Graph> {
    link_impl(name, text, None, options, resolve)
}

pub fn link_with_prelude(
    name: &str,
    text: &str,
    prelude: &str,
    options: &Options,
    resolve: impl FnMut(&str, &str) -> Option<Source>,
) -> Result<Graph> {
    link_impl(name, text, Some(prelude), options, resolve)
}

fn link_impl(
    name: &str,
    text: &str,
    prelude: Option<&str>,
    options: &Options,
    mut resolve: impl FnMut(&str, &str) -> Option<Source>,
) -> Result<Graph> {
    let mut program = hir::Module {
        body: Vec::new(),
        symbols: Vec::new(),
        exports: Vec::new(),
        analysis: Analysis {
            required_units: 0,
            eval_sites: Vec::new(),
        },
    };
    let authored = typescript(name);
    let mut scopes = 0;
    let mut parts = vec![parse_part(
        name.into(),
        text,
        None,
        authored,
        options,
        &mut program,
        &mut scopes,
    )?];
    let mut names = BTreeMap::from([(name.to_owned(), 0)]);
    let prelude = if let Some(text) = prelude {
        let index = parts.len();
        parts.push(parse_part(
            String::new(),
            text,
            None,
            authored,
            options,
            &mut program,
            &mut scopes,
        )?);
        Some(index)
    } else {
        None
    };
    let mut cursor = 0;
    while cursor < parts.len() {
        let part = &parts[cursor];
        let mut new_parts = Vec::new();
        let mut targets = Vec::new();
        let mut failure = None;
        for request in &part.links.requests {
            let span = part.origin.unwrap_or(request.span);
            if request.attributes {
                failure.get_or_insert_with(|| {
                    Diagnostic::new(
                        "s2.import-attributes",
                        "the bundle supplies JavaScript modules without import attributes",
                        span,
                    )
                });
                targets.push(None);
                continue;
            }
            let Some(source) = resolve(&part.name, &request.specifier) else {
                if request.kind == RequestKind::Static {
                    failure.get_or_insert_with(|| {
                        Diagnostic::new(
                            "s2.resolution",
                            format!("no bundled module for {}", request.specifier),
                            span,
                        )
                    });
                }
                targets.push(None);
                continue;
            };
            let next = parts.len() + new_parts.len();
            let target = if let Some(&target) = names.get(&source.name) {
                target
            } else {
                if next == 1024 {
                    return Err(diagnostic(span, "bundle exceeds 1,024 modules"));
                }
                names.insert(source.name.clone(), next);
                let parsed = parse_part(
                    source.name.clone(),
                    &source.text,
                    Some(span),
                    authored,
                    options,
                    &mut program,
                    &mut scopes,
                );
                match parsed {
                    Ok(part) => new_parts.push(part),
                    Err(mut errors) if errors[0].code == "s2.resolution" => {
                        let root = scopes;
                        scopes += 1;
                        new_parts.push(Part {
                            name: source.name,
                            root,
                            body: Vec::new(),
                            asynchronous: false,
                            metadata: None,
                            failure: Some(errors.remove(0)),
                            exports: Vec::new(),
                            links: ModuleLinks::default(),
                            targets: Vec::new(),
                            origin: Some(span),
                        });
                    }
                    Err(errors) => return Err(errors),
                }
                next
            };
            targets.push(Some(target));
        }
        parts[cursor].targets = targets;
        if failure.is_some() {
            parts[cursor].failure = failure;
        }
        parts.extend(new_parts);
        cursor += 1;
    }
    let mut namespace_ids = BTreeMap::new();
    for part in &parts {
        let namespaces = part.links.imports.iter().filter_map(|import| {
            import
                .name
                .is_none()
                .then(|| part.target(import.request))
                .flatten()
        });
        let dynamic =
            part.links
                .requests
                .iter()
                .zip(&part.targets)
                .filter_map(|(request, &target)| {
                    (request.kind == RequestKind::Dynamic)
                        .then_some(target)
                        .flatten()
                });
        for target in namespaces.chain(dynamic) {
            namespace_ids.entry(target).or_insert_with(|| {
                let id = program.symbols.len();
                program.symbols.push(hir::Symbol {
                    name: String::new(),
                    owner: parts[target].root,
                    global: true,
                    captured: false,
                    by_value: false,
                    redeclared: false,
                    immutable: true,
                    lexical: false,
                });
                id
            });
        }
    }
    let mut aliases = BTreeMap::new();
    let mut failures = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        for import in &part.links.imports {
            let Some(target) = part.target(import.request) else {
                continue;
            };
            let id = if let Some(name) = &import.name {
                match resolve_export(&parts, &namespace_ids, target, name, &mut BTreeSet::new()) {
                    Resolution::Found(id) => id,
                    failure => {
                        failures.push((
                            index,
                            Diagnostic::new(
                                "s2.resolution",
                                format!(
                                    "{} export {name} in {}",
                                    if failure == Resolution::Ambiguous {
                                        "ambiguous"
                                    } else {
                                        "missing"
                                    },
                                    parts[target].name
                                ),
                                part.origin.unwrap_or(import.span),
                            ),
                        ));
                        continue;
                    }
                }
            } else {
                namespace_ids[&target]
            };
            aliases.insert(import.binding, id);
        }
    }
    for (index, failure) in failures {
        parts[index].failure.get_or_insert(failure);
    }
    let mut reachable = BTreeSet::new();
    let mut pending = vec![0];
    pending.extend(prelude);
    while let Some(index) = pending.pop() {
        if reachable.insert(index) {
            let part = &parts[index];
            if let Some(error) = &part.failure {
                return Err(vec![error.clone()]);
            }
            pending.extend(part.dependencies());
        }
    }
    let export_bindings = |index| -> BTreeMap<_, _> {
        let mut names = BTreeSet::new();
        exported_names(&parts, index, false, &mut BTreeSet::new(), &mut names);
        names
            .into_iter()
            .filter_map(|name| {
                match resolve_export(&parts, &namespace_ids, index, &name, &mut BTreeSet::new()) {
                    Resolution::Found(id) => Some((name, id)),
                    Resolution::Missing | Resolution::Ambiguous => None,
                }
            })
            .collect()
    };
    let mut exports: BTreeMap<_, _> = export_bindings(0);
    if let Some(index) = prelude {
        for (name, id) in export_bindings(index) {
            exports.entry(name).or_insert(id);
        }
    }
    program.exports = exports.into_iter().collect();
    let namespaces = namespace_ids
        .iter()
        .map(|(&target, &binding)| Namespace {
            target,
            binding,
            exports: export_bindings(target).into_iter().collect(),
        })
        .collect();
    Ok(Graph {
        program,
        parts,
        aliases,
        namespaces,
        prelude,
    })
}

fn exported_names(
    parts: &[Part],
    index: usize,
    exclude_default: bool,
    seen: &mut BTreeSet<usize>,
    result: &mut BTreeSet<String>,
) {
    if !seen.insert(index) {
        return;
    }
    let part = &parts[index];
    for (name, _) in &part.exports {
        if !exclude_default || name != "default" {
            result.insert(name.clone());
        }
    }
    for &star in &part.links.stars {
        if let Some(target) = part.target(star) {
            exported_names(parts, target, true, seen, result);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Resolution {
    Found(hir::Id),
    Missing,
    Ambiguous,
}

fn resolve_export(
    parts: &[Part],
    namespaces: &BTreeMap<usize, hir::Id>,
    index: usize,
    name: &str,
    seen: &mut BTreeSet<(usize, String)>,
) -> Resolution {
    if !seen.insert((index, name.to_owned())) {
        return Resolution::Missing;
    }
    let part = &parts[index];
    if let Some((_, binding)) = part.exports.iter().find(|(key, _)| key == name) {
        return match part.links.imports.iter().find(|i| i.binding == *binding) {
            Some(import) => {
                let Some(target) = part.target(import.request) else {
                    return Resolution::Missing;
                };
                if let Some(name) = &import.name {
                    resolve_export(parts, namespaces, target, name, seen)
                } else {
                    Resolution::Found(namespaces[&target])
                }
            }
            None => Resolution::Found(*binding),
        };
    }
    if name == "default" {
        return Resolution::Missing;
    }
    let mut result = Resolution::Missing;
    for &star in &part.links.stars {
        let Some(target) = part.target(star) else {
            continue;
        };
        let next = resolve_export(parts, namespaces, target, name, seen);
        match (result, next) {
            (_, Resolution::Missing) => {}
            (Resolution::Missing, _) => result = next,
            (a, b) if a == b => {}
            _ => return Resolution::Ambiguous,
        }
    }
    result
}
