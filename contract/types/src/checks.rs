//! Type diagnostics and component checks that require recursive traversal.

use super::{err, infer, ComponentTypes, Ref, Scope, Shapes, Sink, Ty, TypeError, Types};
use contract_syntax::{
    Attr, Component, Expr, File, Node, Owner, Span, TypeExpr, UnOp, HOST_COMMANDS,
};
use std::collections::{BTreeMap, BTreeSet};

mod midi;
mod observe;
mod open_url;
mod permission;
mod sounds;

/// Whether a roster parameter admits `t`. The roster table spells three
/// parameters `any`; each is held to the values its runner entry reads, so a
/// call that would fail at runtime (`isEmpty(5)`) is refused here instead.
/// (`length` is `lists::infer_length`'s.)
pub(super) fn roster_accepts(f: exact_plan::Stdlib, spec: &str, t: &Ty) -> bool {
    use exact_plan::Stdlib;
    match (f, spec) {
        (Stdlib::IsEmpty, "any") => matches!(
            t,
            Ty::String | Ty::Enum(_) | Ty::List(_) | Ty::BoundedList(_, _)
        ),
        (Stdlib::ToString, "any") => matches!(t, Ty::Number | Ty::String | Ty::Enum(_) | Ty::Bool),
        (Stdlib::First | Stdlib::At, "any") => matches!(t, Ty::List(_) | Ty::BoundedList(_, _)),
        _ => t.matches_roster(spec),
    }
}

/// A roster parameter as a refusal spells it.
pub(super) fn roster_spelling(f: exact_plan::Stdlib, spec: &str) -> &str {
    use exact_plan::Stdlib;
    match (f, spec) {
        (Stdlib::Length | Stdlib::IsEmpty, "any") => "string | list",
        (Stdlib::ToString, "any") => "number | string | bool",
        (Stdlib::First | Stdlib::At, "any") => "list",
        // The ISO 4217 codes `"currency"` takes (LLP 1116 D8), too many to spell here.
        (Stdlib::FormatNumber, code) if code.starts_with("\"USD\"") => {
            "\"USD\" | \"EUR\" | … | 0..=100"
        }
        _ => spec,
    }
}

/// Reject recursive functions without revisiting completed subgraphs.
pub(super) fn check_function_cycles(file: &File) -> Result<(), TypeError> {
    let indices: BTreeMap<&str, usize> = file
        .fns
        .iter()
        .enumerate()
        .map(|(i, f)| (f.name.as_str(), i))
        .collect();
    let graph: Vec<Vec<usize>> = file
        .fns
        .iter()
        .map(|f| {
            let mut out = Vec::new();
            calls_in(&f.body, &indices, &mut out);
            out
        })
        .collect();
    fn visit(
        index: usize,
        graph: &[Vec<usize>],
        states: &mut [u8],
        path: &mut Vec<usize>,
    ) -> Option<Vec<usize>> {
        match states[index] {
            2 => return None,
            1 => {
                path.push(index);
                return Some(path.clone());
            }
            _ => {}
        }
        states[index] = 1;
        path.push(index);
        for &callee in &graph[index] {
            if let Some(cycle) = visit(callee, graph, states, path) {
                return Some(cycle);
            }
        }
        path.pop();
        states[index] = 2;
        None
    }
    // Keep completed subgraphs across roots: repeated shared helpers otherwise
    // take exponential work even when no helper is expanded into the app.
    let mut states = vec![0; file.fns.len()];
    let mut path = Vec::new();
    for (i, f) in file.fns.iter().enumerate() {
        if let Some(cycle) = visit(i, &graph, &mut states, &mut path) {
            let names: Vec<_> = cycle.iter().map(|&i| file.fns[i].name.as_str()).collect();
            return err(
                "type-fn-recursive",
                format!(
                    "`fn {}` calls itself ({}): a fn is expanded where it is called, so it cannot recurse — a traversal is the data crate's",
                    f.name,
                    names.join(" → ")
                ),
                f.span,
            );
        }
    }
    Ok(())
}

/// Function calls in expression order, excluding calls outside the authored graph.
fn calls_in(e: &Expr, indices: &BTreeMap<&str, usize>, out: &mut Vec<usize>) {
    out.extend(e.walk().filter_map(|e| match e {
        Expr::Call(n, _, _) => indices.get(n.as_str()).copied(),
        _ => None,
    }));
}

pub(super) use super::enums::accepts_expr;

/// Check compatibility without constructing a discarded merged type.
pub(super) fn can_unify(a: &Ty, b: &Ty) -> bool {
    match (a, b) {
        (Ty::String, Ty::Enum(_)) => true,
        (
            Ty::Id(x, contract_syntax::IdCarrier::String),
            Ty::Id(y, contract_syntax::IdCarrier::Number),
        ) if x == y => true,
        (Ty::Enum(a), Ty::Enum(b)) => b.iter().all(|value| a.contains(value)),
        (Ty::Unknown, _) | (_, Ty::Unknown) => true,
        (Ty::Option(a), Ty::Option(b)) | (Ty::List(a), Ty::List(b) | Ty::BoundedList(b, _)) => {
            can_unify(a, b)
        }
        (Ty::BoundedList(a, max), Ty::BoundedList(b, actual)) => actual <= max && can_unify(a, b),
        (Ty::Action(None), Ty::Action(_)) | (Ty::Action(_), Ty::Action(None)) => true,
        (Ty::Action(Some(a)), Ty::Action(Some(b))) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| can_unify(a, b))
        }
        (a, b) => a == b,
    }
}

/// Format the already-resolved signature only after an arity refusal.
pub(super) fn call_arity<P: std::fmt::Display>(
    name: &str,
    given: usize,
    params: impl IntoIterator<Item = P>,
) -> String {
    let params: Vec<_> = params.into_iter().map(|p| p.to_string()).collect();
    // A trailing optional parameter is spelled `number?` (LLP 1088 D2).
    let required = params.iter().filter(|p| !p.ends_with('?')).count();
    let count = if required == params.len() {
        params.len().to_string()
    } else {
        format!("{required} to {}", params.len())
    };
    if contract_syntax::idioms::is_method(name) && !params.is_empty() {
        // `x.slice(…)` counts what is in its parentheses (LLP 1116.015 D2).
        let rest = &params[1..];
        let required = required.saturating_sub(1);
        let count = if required == rest.len() {
            rest.len().to_string()
        } else {
            format!("{required} to {}", rest.len())
        };
        return format!(
            "`.{name}(…)` takes {count} argument(s), given {}; expected `{}.{name}({})`",
            given.saturating_sub(1),
            match params[0].contains(' ') {
                true => format!("({})", params[0]),
                false => params[0].clone(),
            },
            rest.join(", ")
        );
    }
    format!(
        "`{name}` takes {count} argument(s), given {given}; expected `{name}({})`",
        params.join(", ")
    )
}

/// Describe unknown props and declared choices after the first unknown is found.
pub(super) fn unknown_props(component: &Component, args: &[Attr], span: Span) -> TypeError {
    let mut seen = BTreeSet::new();
    let unknown = args
        .iter()
        .filter(|arg| !component.props.iter().any(|prop| prop.name == arg.name))
        .filter(|arg| seen.insert(arg.name.as_str()))
        .map(|arg| format!("`{}`", arg.name))
        .collect::<Vec<_>>();
    let noun = if unknown.len() == 1 { "prop" } else { "props" };
    let choices = if component.props.is_empty() {
        "this component declares no props".to_owned()
    } else {
        let names = component
            .props
            .iter()
            .map(|prop| format!("`{}`", prop.name))
            .collect::<Vec<_>>()
            .join(", ");
        format!("available props: {names}")
    };
    // One misspelling of one prop the call leaves out is named outright.
    let hint = match unknown.as_slice() {
        [_] => {
            let given = args
                .iter()
                .find(|a| !component.props.iter().any(|p| p.name == a.name));
            let missing = component
                .props
                .iter()
                .filter(|p| !args.iter().any(|a| a.name == p.name))
                .map(|p| p.name.as_str());
            given
                .and_then(|a| contract_syntax::suggestion(&a.name, missing))
                .map(|name| format!("; did you mean `{name}`?"))
                .unwrap_or_default()
        }
        _ => String::new(),
    };
    TypeError {
        id: "type-unknown-prop",
        message: format!(
            "`{}` has no {noun} {}; {choices}{hint}",
            component.name,
            unknown.join(", ")
        ),
        span,
    }
}

impl Shapes {
    pub(super) fn unknown_type(&self, name: &str, span: Span) -> TypeError {
        let primitives = ["number", "string", "bool", "unit", "action"];
        let names = primitives
            .into_iter()
            .chain(
                self.map
                    .keys()
                    .map(String::as_str)
                    .filter(|name| !primitives.contains(name)),
            )
            .map(|name| format!("`{name}`"))
            .collect::<Vec<_>>()
            .join(", ");
        let message = if name == "boolean" {
            format!("unknown type `boolean`: write `bool` instead; known named types: {names}")
        } else {
            format!("unknown type `{name}`; known named types: {names}")
        };
        TypeError {
            id: "type-unknown",
            message,
            span,
        }
    }

    pub(super) fn unknown_field(&self, shape: &str, field: &str, span: Span) -> TypeError {
        let fields = self.map.get(shape).map(Vec::as_slice).unwrap_or_default();
        let names = fields
            .iter()
            .map(|(name, _)| format!("`{name}`"))
            .collect::<Vec<_>>()
            .join(", ");
        let hint = if fields.is_empty() {
            "this shape declares no fields".to_owned()
        } else {
            format!("available fields: {names}")
        };
        let guess = contract_syntax::suggestion(field, fields.iter().map(|(n, _)| n.as_str()))
            .map(|name| format!("; did you mean `{name}`?"))
            .unwrap_or_default();
        TypeError {
            id: "type-unknown-field",
            message: format!("`{shape}` has no field `{field}`; {hint}{guess}"),
            span,
        }
    }
}

/// Reject shape cycles before lowering recursively materializes plan types.
/// The walk keeps its own stack, so a long acyclic chain of shapes reaches
/// the depth refusal instead of exhausting the native one.
pub(super) fn check_shape_cycles(file: &File, shapes: &Shapes) -> Result<(), TypeError> {
    let indices: BTreeMap<&str, usize> = file
        .shapes
        .iter()
        .enumerate()
        .map(|(i, shape)| (shape.name.as_str(), i))
        .collect();
    // 0: unvisited, 1: on the path, 2: done.
    let mut states = vec![0u8; file.shapes.len()];
    for root in 0..file.shapes.len() {
        if states[root] != 0 {
            continue;
        }
        // The path from `root`, each shape with the next field to follow.
        let mut path: Vec<(usize, usize)> = vec![(root, 0)];
        states[root] = 1;
        while let Some(top) = path.last_mut() {
            let (index, cursor) = *top;
            top.1 += 1;
            let Some(field) = file.shapes[index].fields.get(cursor) else {
                states[index] = 2;
                path.pop();
                continue;
            };
            // Wrapper types still depend on their leaf shape. Ask the same
            // resolver as field typing: primitive names take precedence even if
            // an authored shape has that spelling.
            let mut leaf = &field.ty;
            while let TypeExpr::Option(inner, _)
            | TypeExpr::List(inner, _)
            | TypeExpr::BoundedList(inner, _, _) = leaf
            {
                leaf = inner;
            }
            let Ty::Record(name) = shapes.resolve(leaf)? else {
                continue;
            };
            let Some(&next) = indices.get(name.as_str()) else {
                continue;
            };
            match states[next] {
                0 => {
                    states[next] = 1;
                    path.push((next, 0));
                }
                1 => {
                    let start = path.iter().position(|&(i, _)| i == next).unwrap_or(0);
                    let mut cycle: Vec<&str> = path[start..]
                        .iter()
                        .map(|&(i, _)| file.shapes[i].name.as_str())
                        .collect();
                    cycle.push(&name);
                    return err(
                        "type-shape-recursive",
                        format!(
                            "shape field `{}` makes a recursive type cycle ({}); plan values are finite trees",
                            field.name,
                            cycle.join(" -> ")
                        ),
                        field.span,
                    );
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// The lexical scope at each expanded region arm, by tag and arm, whose
/// subject types now, and whether every region's subject typed. A region
/// over a list a later write completes (`state items = []`) is skipped,
/// with all it holds: the view check refuses a list that never types
/// (@ref LLP 1088 D6's two repros, without its fixed point).
fn owner_scopes(
    c: &Component,
    ct: &ComponentTypes,
    types: &Types,
) -> (BTreeMap<(u32, u8), Scope>, bool) {
    let mut scopes = BTreeMap::new();
    let complete = collect_owner_scopes(
        &c.view,
        &types.component_scope(c, ct),
        &types.shapes,
        &mut scopes,
    );
    (scopes, complete)
}

/// The scopes of the arms owning lifted bindings that evaluate inside regions.
pub(super) fn owned_scopes(
    c: &Component,
    ct: &ComponentTypes,
    types: &Types,
    owners: &[Owner],
) -> BTreeMap<(u32, u8), Scope> {
    if !owners.iter().any(|o| matches!(o, Owner::Arm { .. })) {
        return BTreeMap::new();
    }
    owner_scopes(c, ct, types).0
}

/// Infer each lifted child state's initializer where its instance is
/// created: in its use site's scope, after derives and resources have
/// types, so it may read them, a row's item, a `match` binding, and every
/// earlier state (LLP 1017 P4c).
pub(super) fn infer_owned_state_initializers(
    c: &Component,
    ct: &mut ComponentTypes,
    types: &Types,
    owners: Option<&[Owner]>,
) -> Result<(), TypeError> {
    let Some(owners) = owners else {
        return Ok(());
    };
    if owners.iter().all(|o| *o == Owner::Root) {
        return Ok(());
    }
    let (scopes, complete) = owner_scopes(c, ct, types);
    let mut names: Vec<(String, Ref, Ty)> = c
        .props
        .iter()
        .enumerate()
        .map(|(i, p)| (p.name.clone(), Ref::Prop(i as u32), ct.props[i].clone()))
        .collect();
    for (j, p) in c.injects.iter().enumerate() {
        let i = c.props.len() + j;
        names.push((p.name.clone(), Ref::Prop(i as u32), ct.props[i].clone()));
    }
    // What settled before any instance renders: derives and resources.
    let mut settled = Vec::new();
    for (i, d) in c.derives.iter().enumerate() {
        settled.push((d.name.clone(), Ref::Derive(i as u32), ct.derives[i].clone()));
    }
    for (i, r) in c.resources.iter().enumerate() {
        settled.push((
            r.name.clone(),
            Ref::Resource(i as u32),
            ct.resources[i].clone(),
        ));
    }
    for (i, m) in c.mutations.iter().enumerate() {
        let t = Ty::Option(Box::new(ct.mutations[i].clone()));
        settled.push((m.name.clone(), Ref::Mutation(i as u32), t));
    }
    // One scope for every initializer, its second frame grown as each state
    // settles: copying the names for each state is quadratic in a large root.
    let mut base = Scope {
        paginated: crate::pages::indices(c),
        ..Scope::default()
    };
    base.push(settled);
    base.push(names);
    for (i, state) in c.states.iter().enumerate() {
        let regions = match owners.get(i).copied().unwrap_or(Owner::Root) {
            Owner::Root => None,
            Owner::Instance => Some(Vec::new()),
            Owner::Arm { tag, arm } => {
                let Some(owner_scope) = scopes.get(&(tag, arm)) else {
                    if !complete {
                        // Its region was skipped: the view check says why.
                        base.push_name_at(
                            1,
                            (state.name.clone(), Ref::Slot(i as u32), ct.slots[i].clone()),
                        );
                        continue;
                    }
                    return err(
                        "type-row-slot",
                        format!("child state `{}` has no owning region", state.name),
                        state.span,
                    );
                };
                Some(
                    owner_scope
                        .frames
                        .iter()
                        .filter(|frame| frame.region)
                        .cloned()
                        .collect(),
                )
            }
        };
        if let Some(regions) = regions {
            let mut scope = base.clone();
            scope.frames.extend(regions);
            if let Some(e) = super::component::initializer_scope(c, i, &scope, &types.shapes) {
                return Err(e);
            }
            ct.slots[i] = super::component::state_type(state, &scope, &types.shapes)?;
        }
        base.push_name_at(
            1,
            (state.name.clone(), Ref::Slot(i as u32), ct.slots[i].clone()),
        );
    }
    Ok(())
}

fn collect_owner_scopes(
    nodes: &[Node],
    scope: &Scope,
    shapes: &Shapes,
    scopes: &mut BTreeMap<(u32, u8), Scope>,
) -> bool {
    let mut complete = true;
    for node in nodes {
        match node {
            Node::Element { children, .. } | Node::Use { children, .. } => {
                complete &= collect_owner_scopes(children, scope, shapes, scopes);
            }
            Node::Children { .. } => {}
            Node::When {
                tag,
                then,
                otherwise,
                ..
            } => {
                scopes.insert((*tag, 0), scope.clone());
                scopes.insert((*tag, 1), scope.clone());
                complete &= collect_owner_scopes(then, scope, shapes, scopes);
                complete &= collect_owner_scopes(otherwise, scope, shapes, scopes);
            }
            Node::Each {
                tag,
                var,
                index,
                list,
                body,
                ..
            } => {
                complete &= super::match_arms::collect_owner_each(
                    *tag,
                    var,
                    index.as_deref(),
                    list,
                    body,
                    scope,
                    shapes,
                    scopes,
                    &mut collect_owner_scopes,
                );
            }
            Node::Match {
                tag,
                subject,
                some,
                none,
                ..
            } => {
                let Some((inner, none_scope)) = super::match_arms::prepare_owner_match(
                    *tag, subject, &some.0, scope, shapes, scopes,
                ) else {
                    complete = false;
                    continue;
                };
                complete &= collect_owner_scopes(&some.1, &inner, shapes, scopes);
                complete &= collect_owner_scopes(none, &none_scope, shapes, scopes);
            }
            Node::MatchArms {
                tag,
                subject,
                outcome,
                arms,
                ..
            } => {
                complete &= super::match_arms::collect_owner_match_arms(
                    *tag,
                    subject,
                    outcome.as_deref(),
                    arms,
                    scope,
                    shapes,
                    scopes,
                    &mut collect_owner_scopes,
                );
            }
            Node::Let {
                name, value, body, ..
            } => {
                let ty = infer(value, scope, shapes).unwrap_or(Ty::Unknown);
                let mut inner = scope.clone();
                inner.push(vec![(name.clone(), Ref::Local(0), ty)]);
                complete &= collect_owner_scopes(body, &inner, shapes, scopes);
            }
            Node::WithStyle { body, .. } | Node::Section { body, .. } => {
                complete &= collect_owner_scopes(body, scope, shapes, scopes);
            }
            Node::Empty(_) | Node::Hole(_) | Node::Slot { .. } => {}
        }
    }
    complete
}

/// The three pickers' positional arguments (LLP 1069.010 D2): an element
/// id, then `multiple` (a bool) for `showOpenFilePicker` or
/// `suggestedName` (a string) for `showSaveFilePicker`.
fn picker_args(
    name: &str,
    args: &[Expr],
    scope: &Scope,
    shapes: &Shapes,
    span: Span,
) -> Result<(), TypeError> {
    let (usage, second) = match name {
        "showOpenFilePicker" => (
            "showOpenFilePicker(id) or showOpenFilePicker(id, multiple)",
            Some((Ty::Bool, false)),
        ),
        "showSaveFilePicker" => (
            "showSaveFilePicker(id, suggestedName)",
            Some((Ty::String, true)),
        ),
        _ => ("showDirectoryPicker(id)", None),
    };
    let wrong = |at| {
        err(
            "type-file-picker-argument",
            format!("`{name}` takes `{usage}`"),
            at,
        )
    };
    let most = if second.is_some() { 2 } else { 1 };
    let least = match second {
        Some((_, true)) => 2,
        _ => 1,
    };
    if args.len() < least
        || args.len() > most
        || args.iter().any(|a| matches!(a, Expr::NamedArg(..)))
    {
        return wrong(span);
    }
    for (i, arg) in args.iter().enumerate() {
        let want = if i == 0 {
            Ty::String
        } else {
            second.as_ref().map_or(Ty::String, |(t, _)| t.clone())
        };
        let t = infer(arg, scope, shapes)?;
        if want.unify(&t).is_none() {
            return wrong(arg.span());
        }
    }
    Ok(())
}

/// `saveFile(id, from, suggestedName)` (LLP 1069.010 D3): three strings,
/// positional. Whether `from` is granted is the host's to refuse. Or the
/// file's text itself, `saveFile(id, text=…, suggestedName=…)`, so
/// exporting what is on screen is one press: the names
/// are `share`'s `text` and `showSaveFilePicker`'s `suggestedName`.
fn save_file_args(
    args: &[Expr],
    scope: &Scope,
    shapes: &Shapes,
    span: Span,
) -> Result<(), TypeError> {
    let named = |want: &str| {
        args.iter()
            .filter(|a| matches!(a, Expr::NamedArg(n, ..) if n == want))
            .count()
    };
    let positional = args
        .iter()
        .filter(|a| !matches!(a, Expr::NamedArg(..)))
        .count();
    let file = args.len() == 3 && positional == 3;
    let text = args.len() == 3
        && positional == 1
        && named("text") == 1
        && named("suggestedName") == 1
        && !matches!(args[0], Expr::NamedArg(..));
    if !file && !text {
        return err(
            "type-save-file-argument",
            "`saveFile` takes three strings, `saveFile(\"export-file\", \"app:/data/export.json\", \"export.json\")`, or the text to save, `saveFile(\"export-file\", text=body, suggestedName=\"note.md\")`",
            span,
        );
    }
    for arg in args {
        let arg = match arg {
            Expr::NamedArg(_, value, _) => value.as_ref(),
            arg => arg,
        };
        let t = infer(arg, scope, shapes)?;
        if Ty::String.unify(&t).is_none() {
            return err(
                "type-save-file-argument",
                format!("`saveFile`'s arguments are strings, not `{t}`"),
                arg.span(),
            );
        }
    }
    Ok(())
}

/// `share(title=, text=, url=, files=)` (LLP 1069.003 D1; LLP 1125 D12):
/// the Web Share API's member names, named only, at least one of `text`,
/// `url` and `files`; each a string but `files`, a list of strings. A
/// literal file is an `app:/` path or an element's `"#id"`. Whether `url`
/// is absolute and whether the grants cover a path are the host's to
/// refuse: a value is not known here.
fn share_args(args: &[Expr], scope: &Scope, shapes: &Shapes, span: Span) -> Result<(), TypeError> {
    const NAMES: [&str; 4] = ["title", "text", "url", "files"];
    let mut seen = BTreeSet::new();
    for arg in args {
        let Expr::NamedArg(name, value, at) = arg else {
            return err(
                "type-share-argument",
                "`share` takes named arguments: `share(title=…, text=…, url=…)`",
                arg.span(),
            );
        };
        if !NAMES.contains(&name.as_str()) {
            return err(
                "type-share-argument",
                format!(
                    "`share` has no argument `{name}`; it takes title=, text=, url= and files="
                ),
                *at,
            );
        }
        if !seen.insert(name.as_str()) {
            return err(
                "type-share-argument",
                format!("`{name}=` is given twice"),
                *at,
            );
        }
        let t = infer(value, scope, shapes)?;
        if name == "files" {
            share_files(value, &t)?;
            continue;
        }
        if Ty::String.unify(&t).is_none() {
            return err(
                "type-share-argument",
                format!("`{name}=` is a string, not `{t}`"),
                value.span(),
            );
        }
    }
    if !seen.contains("text") && !seen.contains("url") && !seen.contains("files") {
        return err(
            "type-share-argument",
            "`share` needs `text=`, `url=` or `files=`",
            span,
        );
    }
    Ok(())
}

/// `files=`: a list of strings; a literal list shares something, and each
/// literal entry is an `app:/` path or an `"#id"` (LLP 1125 D12).
fn share_files(value: &Expr, t: &Ty) -> Result<(), TypeError> {
    if Ty::List(Box::new(Ty::String)).unify(t).is_none() {
        return err(
            "type-share-argument",
            format!(
                "`files=` is a list of strings, `app:/` paths and `\"#id\"` entries, not `{t}`"
            ),
            value.span(),
        );
    }
    let Expr::List(items, at) = value else {
        return Ok(());
    };
    if items.is_empty() {
        return err("type-share-argument", "`files=[]` shares nothing", *at);
    }
    for item in items {
        let Expr::Str(s, at) = item else { continue };
        let id = s.strip_prefix('#');
        if id.is_some_and(str::is_empty) || (id.is_none() && !s.starts_with("app:/")) {
            return err(
                "type-share-argument",
                format!("`files=` takes `app:/` paths and an element's `\"#id\"`, not \"{s}\""),
                *at,
            );
        }
    }
    Ok(())
}

/// `scrollIntoView("list-id", key, block=, inline=, behavior=, row=)` (LLP
/// 1070.000 §1): a virtualized list's `id` as a literal, a row key, and the
/// web's `ScrollIntoViewOptions` by name with literal values; `row=` names an
/// inner list's outer row. Whether the list exists is the runner's to find.
/// With one positional argument, `scrollIntoView("element-id", block=,
/// inline=, behavior=)` is `Element.scrollIntoView()` on any element by its
/// HTML `id`, as `focus("id")` names one: its scroll
/// containers, innermost first, then the page; the host finds it.
fn into_view_args(
    args: &[Expr],
    scope: &Scope,
    shapes: &Shapes,
    span: Span,
) -> Result<(), TypeError> {
    const USAGE: &str = "`scrollIntoView(\"element-id\", block=\"start\", inline=\"nearest\", behavior=\"auto\")`, or a virtualized list's row by key: `scrollIntoView(\"list-id\", key, …, row=outerKey)`";
    let positional: Vec<_> = args
        .iter()
        .filter(|a| !matches!(a, Expr::NamedArg(..)))
        .collect();
    let (list, key) = match positional.as_slice() {
        [element] => (element, None),
        [list, key] => (list, Some(key)),
        _ => {
            return err(
                "type-scroll-into-view",
                format!("{USAGE}: an element's `id`, or a list's `id` and a row's key, then options by name"),
                span,
            )
        }
    };
    let Some(key) = key else {
        // Any string names the element, as `focus` takes one.
        if !infer(list, scope, shapes)?.is_string() {
            return err(
                "type-scroll-into-view",
                format!("the element is named by its `id`, a string: {USAGE}"),
                list.span(),
            );
        }
        if let Some(Expr::NamedArg(_, _, at)) = args
            .iter()
            .find(|a| matches!(a, Expr::NamedArg(name, ..) if name == "row" || name == "offset"))
        {
            return err(
                "type-scroll-into-view",
                "`row=` and `offset=` go with a list's `id` and a row's key",
                *at,
            );
        }
        return into_view_options(args, scope, shapes, USAGE);
    };
    if !matches!(list, Expr::Str(..)) {
        return err(
            "type-scroll-into-view",
            format!("the list is named by its literal `id`: {USAGE}"),
            list.span(),
        );
    }
    infer(key, scope, shapes)?;
    into_view_options(args, scope, shapes, USAGE)
}

/// The web's `ScrollIntoViewOptions` by name, literal values, each once.
fn into_view_options(
    args: &[Expr],
    scope: &Scope,
    shapes: &Shapes,
    usage: &str,
) -> Result<(), TypeError> {
    let mut seen = BTreeSet::new();
    for arg in args {
        let Expr::NamedArg(name, value, at) = arg else {
            continue;
        };
        if !seen.insert(name.as_str()) {
            return err(
                "type-scroll-into-view",
                format!("`{name}` is given twice"),
                *at,
            );
        }
        let allowed: &[&str] = match name.as_str() {
            "block" | "inline" => &["start", "center", "end", "nearest"],
            "behavior" => &["auto", "instant", "smooth"],
            "offset" => {
                if infer(value, scope, shapes)? != Ty::Number {
                    return err(
                        "type-scroll-into-view",
                        "`offset` is a number of CSS pixels into the row",
                        *at,
                    );
                }
                continue;
            }
            "row" => {
                infer(value, scope, shapes)?;
                continue;
            }
            _ => {
                return err(
                    "type-scroll-into-view",
                    format!("`scrollIntoView` has no option `{name}`: {usage}"),
                    *at,
                )
            }
        };
        match value.as_ref() {
            Expr::Str(s, _) if allowed.contains(&s.as_str()) => {}
            _ => {
                return err(
                    "type-scroll-into-view",
                    format!("`{name}` is one of {}", allowed.join(", ")),
                    *at,
                )
            }
        }
    }
    Ok(())
}

/// A host command's name and arguments (`name(args)` in an action body).
pub(super) fn check_command(
    name: &str,
    args: &[Expr],
    scope: &Scope,
    shapes: &Shapes,
    component: &str,
    span: Span,
) -> Result<(), TypeError> {
    if !HOST_COMMANDS.contains(&name) {
        // A name some component declares as an action is told where it is
        // (LLP 1089 D10): this component's own and its action props and
        // injects are calls, which never reach here.
        let message = match shapes.actions.get(name) {
            Some(owner) if owner != component => format!(
                "`{name}` is an action of `{owner}`, not in `{component}`'s scope; pass it as an `action` prop or `provide` it"
            ),
            None if matches!(name, "showNotification" | "closeNotification" | "setAppBadge" | "clearAppBadge") => format!(
                "`{name}` is not a built-in host command; Exact's `@exact/notifications` package provides `scheduleLocal`, `subscribePush`, and `unsubscribePush` (`modules/registry/declarations/notifications.json`)"
            ),
            _ => format!(
                "`{name}` is not a host command; the hosts answer {}",
                HOST_COMMANDS.join(", ")
            ),
        };
        return err("type-unknown-command", message, span);
    }
    if super::frame_commands::is(name) {
        return super::frame_commands::command_args(name, args, scope, shapes, span);
    }
    if name == "copyText" && args.len() != 1 {
        return err("type-arity", "`copyText(value)` takes one argument", span);
    }
    if name == "relaunch" && !args.is_empty() {
        return err("type-relaunch", "`relaunch()` takes no arguments", span);
    }
    if name == "preventDefault" && !args.is_empty() {
        return err(
            "type-prevent-default",
            "`preventDefault()` takes no arguments: it prevents the default action of the event that ran this action (a key's, a wheel's scroll, a `beforeunload`'s close)",
            span,
        );
    }
    if matches!(name, "showPopover" | "hidePopover" | "togglePopover") {
        return super::selection::popover_args(name, args, scope, shapes, span);
    }
    if name == "exitFullscreen" && !args.is_empty() {
        return err(
            "type-exit-fullscreen",
            "`exitFullscreen()` takes no arguments: the document (on the Mac, the window) leaves full screen",
            span,
        );
    }
    // @ref LLP 1069.010 — one opacity, 0 (unseen) to 1 (opaque).
    if name == "setWindowOpacity" {
        let fits = match args {
            [Expr::Number(n, _)] => (0.0..=1.0).contains(n),
            [Expr::Unary(UnOp::Neg, inner, _)] => matches!(**inner, Expr::Number(n, _) if n == 0.0),
            [arg] => matches!(infer(arg, scope, shapes)?, Ty::Number),
            _ => false,
        };
        if fits {
            return Ok(());
        }
        return err(
            "type-window-opacity",
            "`setWindowOpacity(opacity)` takes the window's opacity as a number from 0 (unseen) to 1 (opaque)",
            span,
        );
    }
    if name == "openWindow" {
        return super::routes::check_open_window(args, scope, shapes, span);
    }
    if name == "hideWindow" && !args.is_empty() {
        return err(
            "type-hide-window",
            "`hideWindow()` takes no arguments: the session's window is put away and the app keeps running, as when the person closes it under `keepRunning`; bare `focus()` shows it again",
            span,
        );
    }
    if name == "close" && args.len() > 1 {
        return err(
            "type-close",
            "`close()` closes the window this session shows, without asking its `beforeunload` again; `close(id)` closes the dialog with that `id` (LLP 1101.001 P5); nothing else",
            span,
        );
    }
    if name == "stopPropagation" && !args.is_empty() {
        return err(
            "type-stop-propagation",
            "`stopPropagation()` takes no arguments: it stops the event that ran this action (a key, focus, the pointer's down or up, a wheel) at this handler, so no ancestor's handler hears it",
            span,
        );
    }
    if name == "share" {
        return share_args(args, scope, shapes, span);
    }
    if name == "saveFile" {
        return save_file_args(args, scope, shapes, span);
    }
    if name == "requestPermission" {
        return permission::args(args, scope, shapes, span);
    }
    if name == "openURL" {
        return open_url::args(args, scope, shapes, span);
    }
    if name.starts_with("show") && name.ends_with("Picker") && name != "showPicker" {
        return picker_args(name, args, scope, shapes, span);
    }
    if name == "scrollIntoView" {
        return into_view_args(args, scope, shapes, span);
    }
    // `Element.scrollBy(x, y)` by the element's `id`: pixels, as the web's
    // (in a terminal a row is 16, a column 8).
    if name == "scrollBy" {
        const USAGE: &str = "`scrollBy(\"element-id\", x, y)`, pixels to move by";
        let ok = match args {
            [id, x, y] => {
                infer(id, scope, shapes)?.is_string()
                    && infer(x, scope, shapes)? == Ty::Number
                    && infer(y, scope, shapes)? == Ty::Number
            }
            _ => false,
        };
        if !ok {
            return err(
                "type-scroll-by",
                format!("{USAGE}: an `id` string, then two numbers"),
                span,
            );
        }
        return Ok(());
    }
    if [
        "fastSeek",
        "load",
        "requestPictureInPicture",
        "exitPictureInPicture",
    ]
    .contains(&name)
    {
        return super::media::command_args(name, args, scope, shapes, span);
    }
    if name == "removeAllRanges" && !args.is_empty() {
        return err(
            "type-remove-all-ranges",
            "`removeAllRanges()` takes no arguments",
            span,
        );
    }
    if name == "setSelectionRange" {
        return crate::selection::selection_range_args(args, scope, shapes, span);
    }
    if name == "setRangeText" {
        return crate::selection::range_text_args(args, scope, shapes, span);
    }
    if name == "setRootFontSize" {
        return root_font_size_args(args, scope, shapes, span);
    }
    if name == "setLocale" {
        return super::strings::set_locale_args(args, scope, shapes, span);
    }
    // @ref LLP 1021 §5.3.1 — one factor, CSS px per device-independent
    // pixel: 1 is Actual Size.
    if name == "setPageZoom" {
        let fits = match args {
            [Expr::Number(n, _)] => *n > 0.0,
            [arg] => matches!(infer(arg, scope, shapes)?, Ty::Number),
            _ => false,
        };
        if fits {
            return Ok(());
        }
        return err(
            "type-page-zoom",
            "`setPageZoom(factor)` takes the page zoom as a number above 0: `setPageZoom(1.25)` is 125%, `setPageZoom(1)` Actual Size",
            span,
        );
    }
    // @ref LLP 1121 D5 — an axis and its value; lowering checks literal
    // ones against the design's axes.
    if name == "setMode" {
        let [axis, value] = args else {
            return err("type-set-mode", "`setMode(axis, value)` takes an axis of the app's design and one of its values: `setMode(\"dark-style\", \"dim\")`", span);
        };
        for a in [axis, value] {
            if !matches!(infer(a, scope, shapes)?, Ty::String) {
                return err(
                    "type-set-mode",
                    "`setMode(axis, value)` takes two strings: `setMode(\"dark-style\", \"dim\")`",
                    a.span(),
                );
            }
        }
        return Ok(());
    }
    if matches!(
        name,
        "playSound" | "playSounds" | "stopSounds" | "setSounds" | "haptic"
    ) {
        return sounds::args(name, args, scope, shapes, span);
    }
    if matches!(name, "requestMIDIAccess" | "sendMIDI") {
        return midi::args(name, args, scope, shapes, span);
    }
    if name.starts_with("observe") {
        return observe::args(name, args, scope, shapes, span);
    }
    if name == "postMessage" {
        // The web's argument order, `postMessage(message, target)`: the target
        // is a surface name or the id of an iframe.
        const USAGE: &str = "`postMessage(text, \"world\")`";
        let [text, surface] = args else {
            return err(
                "type-post-message",
                format!("{USAGE}: the message, then a canvas surface name or iframe id"),
                span,
            );
        };
        if !infer(text, scope, shapes)?.is_string() {
            return err(
                "type-post-message",
                format!("the message is a string: {USAGE}"),
                text.span(),
            );
        }
        if !infer(surface, scope, shapes)?.is_string() {
            return err(
                "type-post-message",
                format!("the target is a string naming a canvas surface or iframe id: {USAGE}"),
                surface.span(),
            );
        }
        return Ok(());
    }
    for arg in args {
        infer(arg, scope, shapes)?;
    }
    Ok(())
}

/// `setRootFontSize(px)`, a number of CSS pixels, `setRootFontSize("125%")`,
/// a percentage of the host's size that follows it (LLP 1121 D6), or
/// `setRootFontSize("medium")`, CSS's keyword for the host's own size (LLP
/// 1069.000 D3). A size the source spells as zero or less, or a string that
/// is neither, is refused here; a computed one, when it runs.
fn root_font_size_args(
    args: &[Expr],
    scope: &Scope,
    shapes: &Shapes,
    span: Span,
) -> Result<(), TypeError> {
    let fits = match args {
        [Expr::Str(s, _)] => s == "medium" || exact_num::css_percent(s).is_some(),
        [Expr::Number(n, _)] => *n > 0.0,
        [arg] => matches!(infer(arg, scope, shapes)?, Ty::Number | Ty::String),
        _ => false,
    };
    if fits {
        return Ok(());
    }
    err(
        "type-root-font-size",
        "`setRootFontSize(px)` takes the root font size in px, above 0 (`rem` follows it, as `:root { font-size }`), `setRootFontSize(\"125%\")` a percentage of the host's size above 0, which keeps following it, or `setRootFontSize(\"medium\")` for the host's own size",
        span,
    )
}

#[inline(never)]
fn check_view_element(
    tag: &str,
    positional: &[Expr],
    attrs: &[Attr],
    instance: u32,
    scope: &Scope,
    shapes: &Shapes,
    sink: &mut Sink,
) {
    for p in positional {
        // `scroll document` and `input switch` are words, not names
        // (LLP 1048.003 D4, LLP 1069.001 D1).
        if !contract_syntax::is_scroll_document(tag, p)
            && !contract_syntax::is_input_switch(tag, p)
            && !contract_syntax::is_input_multiple(tag, p)
        {
            sink.keep(infer(p, scope, shapes));
        }
    }
    for a in attrs {
        if a.name == "surface" {
            match check_surface(a, scope, shapes) {
                Ok(checked) => sink.surface_arguments(instance, a.span, checked),
                Err(error) => sink.push(error),
            }
        } else {
            sink.keep_unit(check_attr(a, scope, shapes));
        }
    }
}

#[inline(never)]
fn check_view_cond(cond: &Expr, scope: &Scope, shapes: &Shapes, sink: &mut Sink) {
    match infer(cond, scope, shapes) {
        Ok(Ty::Bool) => {}
        Ok(_) => sink.push(TypeError {
            id: "type-condition",
            message: "`if` needs a bool".into(),
            span: cond.span(),
        }),
        Err(e) => sink.push(e),
    }
}

/// Check a view, recording each attribute's refusal and moving on. A
/// region whose subject does not type has no scope for its body, which is
/// then left to the next run.
pub(super) fn check_view(nodes: &[Node], scope: &Scope, shapes: &Shapes, sink: &mut Sink) {
    for n in nodes {
        match n {
            Node::Children { .. } => {}
            Node::Element {
                tag,
                positional,
                attrs,
                children,
                instance,
                ..
            } => {
                check_view_element(tag, positional, attrs, *instance, scope, shapes, sink);
                check_view(children, scope, shapes, sink);
            }
            Node::Use { args, children, .. } => {
                check_view(children, scope, shapes, sink);
                for a in args {
                    sink.keep(infer(&a.value, scope, shapes));
                }
            }
            Node::When {
                cond,
                then,
                otherwise,
                ..
            } => {
                check_view_cond(cond, scope, shapes, sink);
                check_view(then, scope, shapes, sink);
                check_view(otherwise, scope, shapes, sink);
            }
            Node::Each {
                var,
                index,
                list,
                key,
                body,
                ..
            } => super::match_arms::check_view_each(
                var,
                index.as_deref(),
                list,
                key,
                body,
                scope,
                shapes,
                sink,
            ),
            Node::Match {
                subject,
                some,
                none,
                ..
            } => {
                let (some_scope, none_scope) = super::match_arms::prepare_view_option_match(
                    subject, &some.0, scope, shapes, sink,
                );
                if let Some(inner) = some_scope {
                    check_view(&some.1, &inner, shapes, sink);
                }
                check_view(none, &none_scope, shapes, sink);
            }
            Node::MatchArms {
                subject,
                outcome,
                arms,
                span,
                ..
            } => super::match_arms::check_view_match(
                subject,
                outcome.as_deref(),
                arms,
                *span,
                scope,
                shapes,
                sink,
            ),
            Node::Let {
                name,
                value,
                body,
                span,
            } => super::match_arms::check_view_let(name, value, body, *span, scope, shapes, sink),
            Node::WithStyle { attrs, body, .. } => {
                super::match_arms::check_view_with_style(attrs, body, scope, shapes, sink)
            }
            Node::Section {
                attrs, when, body, ..
            } => super::match_arms::check_view_section(
                attrs,
                when.as_ref(),
                body,
                scope,
                shapes,
                sink,
            ),
            Node::Empty(_) | Node::Hole(_) | Node::Slot { .. } => {}
        }
    }
}

/// The surface name belongs to the drawer; only its arguments are expressions.
fn check_surface(a: &Attr, scope: &Scope, shapes: &Shapes) -> Result<Vec<Ty>, TypeError> {
    let mut checked = Vec::new();
    if let Expr::Call(_, args, _) = &a.value {
        let named = args.iter().any(|arg| matches!(arg, Expr::NamedArg(..)));
        let mut names = std::collections::BTreeSet::new();
        for arg in args {
            let value = match arg {
                Expr::NamedArg(name, value, span) => {
                    if !names.insert(name) {
                        return err(
                            "type-surface-argument",
                            format!("duplicate surface argument `{name}`"),
                            *span,
                        );
                    }
                    value.as_ref()
                }
                _ if named => {
                    return err(
                        "type-surface-argument",
                        format!(
                            "use either named or positional surface arguments (`{}` is named)",
                            args.iter()
                                .find_map(|arg| match arg {
                                    Expr::NamedArg(name, _, _) => Some(name),
                                    _ => None,
                                })
                                .unwrap()
                        ),
                        arg.span(),
                    )
                }
                _ => arg,
            };
            checked.push(infer(value, scope, shapes)?);
        }
    }
    Ok(checked)
}

/// One element attribute's value.
pub(super) fn check_attr(a: &Attr, scope: &Scope, shapes: &Shapes) -> Result<(), TypeError> {
    if let ("dataTransfer", Expr::Call(name, args, _)) = (a.name.as_str(), &a.value) {
        if name == "DataTransfer" {
            for field in args {
                if let Expr::NamedArg(_, value, _) = field {
                    infer(value, scope, shapes)?;
                }
            }
            return Ok(());
        }
    }
    if a.name == "class" {
        // `class=Name` names a `style`, resolved at lowering; `class=(cond ?
        // A : B)` chooses between two, and only its condition is typed here.
        return match &a.value {
            Expr::Ident(..) => Ok(()),
            Expr::Ternary(cond, yes, no, _)
                if matches!((&**yes, &**no), (Expr::Ident(..), Expr::Ident(..))) =>
            {
                let tc = infer(cond, scope, shapes)?;
                if tc != Ty::Bool {
                    return err(
                        "type-condition",
                        format!("a condition must be a bool, given `{tc}`"),
                        cond.span(),
                    );
                }
                Ok(())
            }
            _ => err(
                "type-class-name",
                "`class=` names a style declared with `style Name`, or chooses between two: `class=(cond ? A : B)`",
                a.span,
            ),
        };
    }
    if shapes.style_attr.is_some_and(|style| style(&a.name)) {
        return style_value(&a.value, scope, shapes).map(|_| ());
    }
    // @ref LLP 1053.000.000.000 D1 — `glassGroup` alone may put the literal
    // `"auto"` beside numbers in a choice; lowering rewrites it to `-1`.
    if a.name == "glassGroup" {
        return glass_group_value(&a.value, scope, shapes).map(|_| ());
    }
    if super::component::handler_attr(&a.name) {
        if let Some(checked) = handler_action(&a.name, &a.value, scope, shapes) {
            return checked;
        }
    }
    infer(&a.value, scope, shapes).map(|_| ())
}

/// A handler's value where `infer` would read it as something else. A
/// handler names an action of its own component or an action prop, as
/// lowering binds it (and analyze's `check_handler` holds it to): a call
/// is the action's even where an app `fn` shares the name, which a call in
/// an expression reaches first; a name that is only a `fn`, or another
/// component's action, is refused as a handler's, not typed as the fn or
/// left to the roster's refusal. `None` leaves the value to `infer`.
fn handler_action(
    attr: &str,
    value: &Expr,
    scope: &Scope,
    shapes: &Shapes,
) -> Option<Result<(), TypeError>> {
    let (name, args, span) = match value {
        Expr::Ident(n, span) => (n, &[][..], *span),
        Expr::Call(n, args, span) => (n, args.as_slice(), *span),
        _ => return None,
    };
    match scope.lookup(name) {
        Some((target @ (Ref::Action(_) | Ref::Prop(_)), Ty::Action(params))) => {
            // A call with any count of arguments, `pick()` too: `infer`
            // would type it as the fn.
            if matches!(value, Expr::Call(..)) && shapes.fns.contains_key(name) {
                let checked = super::component::action_call(
                    name,
                    target,
                    params.as_deref(),
                    args,
                    span,
                    scope,
                    shapes,
                );
                return Some(checked.map(|_| ()));
            }
            None
        }
        Some(_) => None,
        None => {
            let names =
                format!("`{attr}=` names an action of its own component or an `action` prop");
            let message = match shapes.actions.get(name) {
                Some(owner) => format!(
                    "`{name}` is an action of `{owner}`, not in `{}`'s scope: {names}; pass it as one (`{name}: action` under `props`, `{name}={name}` at the use) or `provide` it",
                    scope.component()
                ),
                None if shapes.fns.contains_key(name) => {
                    format!("`{name}` is a `fn`, not an action: {names}")
                }
                None => return None,
            };
            Some(err("type-handler-action", message, span))
        }
    }
}

#[path = "checks/values.rs"]
mod values;
use values::{glass_group_value, style_value};

#[cfg(test)]
#[path = "checks/list_maximum_tests.rs"]
mod list_maximum_tests;

pub(crate) fn option_field_error(
    opt_ty: &Ty,
    inner: &Ty,
    field: &str,
    shapes: &Shapes,
    span: Span,
) -> TypeError {
    let fix = match inner {
        Ty::Record(shape) if shapes.field(shape, field).is_some() => format!(
            "; unwrap the optional value first with `match <expr>:` / `case some(v): v.{field}` / `case none:` (or `match` on a mutation reply)"
        ),
        _ => String::new(),
    };
    TypeError {
        id: "type-not-a-record",
        message: format!("`{opt_ty}` has no fields{fix}"),
        span,
    }
}

pub(crate) fn option_compare_error(ta: &Ty, tb: &Ty, span: Span) -> TypeError {
    let hint = match (ta, tb) {
        (Ty::Option(inner), other) if inner.unify(other).is_some() => {
            "; compare as options (`opt == some(val)`) or handle absence explicitly with `match opt:` / `case some(v): ...` / `case none: ...`"
        }
        (other, Ty::Option(inner)) if inner.unify(other).is_some() => {
            "; compare as options (`some(val) == opt`) or handle absence explicitly with `match opt:` / `case some(v): ...` / `case none: ...`"
        }
        _ => "",
    };
    TypeError {
        id: "type-operand",
        message: format!("cannot compare `{ta}` with `{tb}`{hint}"),
        span,
    }
}
