//! Collections' row shapes and authored write status sites (LLP 1172.026.006).

use super::{err, infer, records, Scope, Shapes, StatusRef, Ty, TypeError};
use contract_syntax::{
    CollectionDecl, CollectionOp, CollectionWrite, Expanded, Expr, File, Instance, Node, Span,
};
use std::collections::{BTreeMap, BTreeSet};

mod bindings;

#[derive(Debug, Clone, Default)]
pub(super) struct Collections {
    declarations: Vec<CollectionDecl>,
    pub(super) writes: BTreeMap<Span, CollectionWrite>,
    owners: BTreeMap<(u32, u32), Span>,
    results: BTreeMap<Span, BTreeMap<String, Span>>,
    pub(super) reads: BTreeSet<Span>,
    pub(super) names: BTreeMap<Span, Span>,
    component_spans: BTreeMap<String, Span>,
}

impl Collections {
    pub(super) fn collection(&self, name: &str, span: Span) -> Option<&CollectionDecl> {
        self.declarations
            .iter()
            .find(|decl| decl.span.source_id == span.source_id && decl.name == name)
    }

    pub(super) fn status(&self, name: &str, span: Span) -> Option<StatusRef> {
        if let Some(decl) = self.collection(name, span) {
            return Some(StatusRef::Collection(decl.span));
        }
        self.result(name, span)
            .filter(|site| site.source_id == span.source_id)
            .map(StatusRef::Write)
    }

    fn result(&self, name: &str, span: Span) -> Option<Span> {
        let (_, owner) = self
            .owners
            .range((span.source_id, 0)..=(span.source_id, span.line))
            .next_back()?;
        self.results.get(owner)?.get(name).copied()
    }

    pub(super) fn foreign_result(&self, component: &str, name: &str, span: Span) -> bool {
        self.component_spans
            .get(component)
            .and_then(|owner| self.results.get(owner))
            .and_then(|results| results.get(name))
            .is_some_and(|site| site.source_id != span.source_id)
    }
}

impl Shapes {
    /// Whether a write can bind its generated id in its action block.
    pub fn named_origin_add(&self, site: Span) -> bool {
        self.collections.as_ref().is_some_and(|collections| {
            collections.writes.get(&site).is_some_and(|write| {
                write.op == CollectionOp::Add
                    && write.result.is_some()
                    && collections
                        .collection(&write.target, write.target_span)
                        .is_some_and(|decl| decl.served.is_none())
            })
        })
    }

    /// Resolve `<write>.id` in the component that authored the reference.
    /// The caller checks whether that write is in scope at this point.
    pub fn write_id_site(&self, expr: &Expr) -> Option<Span> {
        let Expr::Member(obj, field, _) = expr else {
            return None;
        };
        let Expr::Ident(name, at) = obj.as_ref() else {
            return None;
        };
        if field != "id" {
            return None;
        }
        match self.collections.as_ref()?.status(name, *at) {
            Some(StatusRef::Write(site)) => Some(site),
            _ => None,
        }
    }
}

/// Refuse the second collection and return the first declaration's location.
pub fn collection_count_error<'a>(
    mut declarations: impl Iterator<Item = &'a CollectionDecl>,
) -> Option<(TypeError, Span)> {
    let first = declarations.next()?;
    let second = declarations.next()?;
    // A served collection is its app's one collection in this slice.
    let id = match first.served.is_some() || second.served.is_some() {
        true => "lower-collection-source",
        false => "type-collection-count",
    };
    Some((
        TypeError {
            id,
            message: format!(
                "the first collection is `{}` at {}; keep it and remove `{}`",
                first.name, first.span, second.name
            ),
            span: second.span,
        },
        first.span,
    ))
}

/// Each field of an origin collection's row shape that the origin cannot
/// hold, refused at its declaration. A row holds strings, numbers and bools
/// in this slice; a string enum and an `Id` are carried as one of them.
pub(super) fn unheld_fields(file: &File, shapes: &Shapes) -> Vec<TypeError> {
    let mut refused = Vec::new();
    for decl in file.collections() {
        let Some(shape) = file.shapes.iter().find(|s| s.name == decl.shape) else {
            continue;
        };
        for field in &shape.fields {
            let Some((_, ty)) = shapes.field(&shape.name, &field.name) else {
                continue;
            };
            if decl.served.is_some() {
                // A served row is flat: a string, number or bool, or an option of one.
                let flat = |ty: &Ty| matches!(ty, Ty::String | Ty::Number | Ty::Bool);
                if flat(ty) || matches!(ty, Ty::Option(inner) if flat(inner)) {
                    continue;
                }
                refused.push(TypeError {
                    id: "lower-collection-shape",
                    message: format!(
                        "field `{}` of shape `{}` is `{ty}`, which served collection `{}` (at {}) cannot hold: a served row holds a string, number or bool, or an option of one, in each field; an enum, an id, a nested record or a list is later work",
                        field.name, shape.name, decl.name, decl.span
                    ),
                    span: field.span,
                });
                continue;
            }
            if matches!(
                ty,
                Ty::String | Ty::Number | Ty::Bool | Ty::Enum(_) | Ty::Id(..)
            ) {
                continue;
            }
            refused.push(TypeError {
                id: "type-collection-field",
                message: format!(
                    "field `{}` of shape `{}` is `{ty}`, which collection `{}` (at {}) cannot hold: an origin's row holds a string, number or bool in each field, so make `{}` one of these",
                    field.name, shape.name, decl.name, decl.span, field.name
                ),
                span: field.span,
            });
        }
    }
    refused
}

pub(super) fn declare(file: &File, shapes: &Shapes) -> Result<Option<Box<Collections>>, TypeError> {
    let mut writes = file.names.collection_writes().peekable();
    if file.collections().is_empty() && writes.peek().is_none() {
        return Ok(None);
    }
    if let Some((error, _)) = collection_count_error(file.collections().iter()) {
        return Err(error);
    }
    let mut checked = Collections {
        declarations: file.collections().to_vec(),
        reads: file.names.collection_reads().iter().copied().collect(),
        names: file.names.names.clone(),
        ..Collections::default()
    };
    for decl in &checked.declarations {
        if !shapes.declared.contains(&decl.shape) {
            return err(
                "type-collection-shape",
                format!(
                    "`{}` needs a declared row shape; declare `shape {}`",
                    decl.name, decl.shape
                ),
                decl.shape_span,
            );
        }
        let width = shapes.map.get(&decl.shape).map_or(0, Vec::len);
        if width > exact_plan::collection::ROW_FIELDS {
            return err(
                "type-collection-width",
                format!(
                    "shape `{}` has {width} fields; a row of `{}` holds at most {}, the fields one instruction addresses: move the rest into another shape",
                    decl.shape, decl.name, exact_plan::collection::ROW_FIELDS
                ),
                decl.shape_span,
            );
        }
        if decl.served.is_some() {
            // A served key is a string or a number, never optional.
            let keys = std::iter::once((decl.key.as_str(), decl.key_span))
                .chain(decl.second_key.as_ref().map(|(k, s)| (k.as_str(), *s)));
            for (field, at) in keys {
                if !matches!(
                    shapes.field(&decl.shape, field),
                    Some((_, Ty::String | Ty::Number))
                ) {
                    return err(
                        "lower-collection-key",
                        format!(
                            "give shape `{}` the key field `{field}: string` or `{field}: number`, not optional",
                            decl.shape
                        ),
                        at,
                    );
                }
            }
        } else if !matches!(shapes.field(&decl.shape, &decl.key), Some((_, Ty::String))) {
            return err(
                "type-collection-key",
                format!(
                    "give shape `{}` the key field `{}: string`",
                    decl.shape, decl.key
                ),
                decl.key_span,
            );
        }
        if decl.served.is_none()
            && decl.order != decl.key
            && !matches!(
                shapes.field(&decl.shape, &decl.order),
                Some((_, Ty::String | Ty::Number))
            )
        {
            return err(
                "type-collection-order-field",
                format!(
                    "order `{}` by one declared string or number field of `{}`; declare `{}` as a required string or number, or use `order ({})`",
                    decl.name, decl.shape, decl.order, decl.key
                ),
                decl.order_span,
            );
        }
    }
    if !checked.reads.is_empty() {
        checked.check_windows(file)?;
    }
    let mut actions = BTreeMap::new();
    for component in &file.components {
        let at = component.span;
        checked.owners.insert((at.source_id, at.line), at);
        checked.component_spans.insert(component.name.clone(), at);
        let members = contract_syntax::members::declared(component)
            .map(|(_, _, span)| span)
            .chain(component.tasks.iter().map(|task| task.span))
            .chain(component.sequences.iter().map(|sequence| sequence.span));
        // A members file has one block. Its first member starts this
        // component's scope there, even when it precedes the first action.
        for site in members.filter(|site| site.source_id != at.source_id) {
            checked.owners.insert((site.source_id, site.line), at);
        }
        for action in &component.actions {
            actions.insert(action.span, at);
        }
    }
    for (&site, write) in writes {
        let Some(owner) = actions.get(&write.action) else {
            continue;
        };
        if let Some((name, at)) = &write.result {
            let results = checked.results.entry(*owner).or_default();
            if let Some(first) = results.insert(name.clone(), site) {
                return err(
                    "type-write-result-name",
                    format!(
                        "`{name}` already names a write at {first}; choose a distinct result name"
                    ),
                    *at,
                );
            }
        }
        checked.writes.insert(site, write.clone());
    }
    if !checked.results.is_empty() {
        for component in &file.components {
            // Lifted actions inherit a larger scope. Check their result names
            // against the declarations of the authored component.
            if let Some(results) = checked.results.get(&component.span) {
                for (name, _, _) in contract_syntax::members::declared(component) {
                    if let Some(site) = results.get(name) {
                        let (_, at) = checked.writes[site].result.as_ref().unwrap();
                        return result_name_error(name, *at);
                    }
                }
            }
            checked.check_bindings(component)?;
        }
    }
    Ok(Some(Box::new(checked)))
}

fn result_name_error<T>(name: &str, span: Span) -> Result<T, TypeError> {
    err(
        "type-write-result-name",
        format!("`{name}` is already visible here; choose a distinct write result name"),
        span,
    )
}

pub(super) fn window_error(name: &str, span: Span) -> TypeError {
    TypeError {
        id: "type-collection-window",
        message: format!(
            "read `{name}` in one windowed list: put `for row in {name}` directly under `list virtualized=true` with literal `height` and `estimated-item-height`, and omit `key=`"
        ),
        span,
    }
}

impl Collections {
    fn check_windows(&self, file: &File) -> Result<(), TypeError> {
        let mut direct = BTreeSet::new();
        let mut used = BTreeSet::new();
        for node in file.components.iter().flat_map(|c| Node::walk(&c.view)) {
            if let Node::Element {
                tag,
                attrs,
                children,
                ..
            } = node
            {
                let attr = |name| attrs.iter().find(|a| a.name == name).map(|a| &a.value);
                let is_num_lit = |e: Option<&Expr>| {
                    matches!(e, Some(Expr::Number(..)))
                        || matches!(
                            e,
                            Some(Expr::Call(n, args, _))
                                if (n == "__i53" || n == "__f64")
                                    && matches!(args.as_slice(), [Expr::Number(..)])
                        )
                };
                if tag == "list"
                    && matches!(attr("virtualized"), Some(Expr::Bool(true, _)))
                    && is_num_lit(attr("height"))
                    && is_num_lit(attr("estimated-item-height"))
                {
                    direct.extend(children.iter().map(Node::span));
                }
            }
            if let Node::Each {
                list: Expr::Ident(name, at),
                span,
                ..
            } = node
            {
                if self.reads.contains(at) {
                    let Some(decl) = self.collection(name, *at) else {
                        return Err(window_error(name, *at));
                    };
                    if !direct.contains(span) || !used.insert(decl.span) {
                        return Err(window_error(name, *at));
                    }
                }
            }
        }
        Ok(())
    }
}

pub(super) fn check_placements(
    collections: &Collections,
    expanded: &Expanded,
    file: &File,
) -> Result<(), TypeError> {
    if collections.reads.is_empty() {
        return Ok(());
    }

    #[derive(Clone, Copy)]
    struct Placement<'a> {
        name: &'a str,
        read: Span,
        instance: u32,
    }

    impl Placement<'_> {
        fn span(self, id: u32, expanded: &Expanded) -> Span {
            if id == 0 {
                self.read
            } else {
                expanded.instances[id as usize].span.unwrap_or(self.read)
            }
        }
    }

    #[derive(Clone, Copy)]
    enum Repeat<'a> {
        None,
        RouteStack(&'a str),
        RouteArm,
        Other,
    }

    fn is_route_stack(list: &Expr, file: &File) -> bool {
        let Some(routes) = &file.routes else {
            return false;
        };
        if file.fns.iter().any(|f| f.name == "stack") {
            return false;
        }
        matches!(
            list,
            Expr::Call(callee, args, _)
                if callee == "stack"
                    && matches!(args.as_slice(), [Expr::Ident(arg, _)] if arg == &routes.slot)
        )
    }

    fn is_entry_member(expr: &Expr, entry: &str, member: &str) -> bool {
        matches!(
            expr,
            Expr::Member(obj, field, _)
                if field == member && matches!(obj.as_ref(), Expr::Ident(name, _) if name == entry)
        )
    }

    fn is_route_arm(cond: &Expr, entry: &str) -> bool {
        matches!(
            cond,
            Expr::Binary(contract_syntax::BinOp::Eq, left, right, _)
                if (is_entry_member(left, entry, "name") && matches!(right.as_ref(), Expr::Str(..)))
                    || (is_entry_member(right, entry, "name") && matches!(left.as_ref(), Expr::Str(..)))
        )
    }

    fn branch<'a>(
        nodes: &'a [Node],
        repeat: Repeat<'a>,
        collections: &Collections,
        expanded: &Expanded,
        file: &File,
    ) -> Result<Option<Placement<'a>>, TypeError> {
        let mut seen: Option<Placement<'_>> = None;
        for node in nodes {
            let here = match node {
                Node::Each {
                    tag,
                    list: Expr::Ident(name, at),
                    ..
                } if collections.reads.contains(at) => Some(Placement {
                    name,
                    read: *at,
                    instance: expanded.region_instances[tag],
                }),
                _ => None,
            };
            if let Some(here) = here {
                if !matches!(repeat, Repeat::None | Repeat::RouteArm) {
                    return err(
                        "type-collection-window",
                        format!("move the window for `{}` outside the enclosing repeat so it has one live instance", here.name),
                        here.span(here.instance, expanded),
                    );
                }
            }
            let (first_repeat, second_repeat) = match node {
                Node::Each { var, list, key, .. } => {
                    let body = match repeat {
                        Repeat::None
                            if is_route_stack(list, file) && is_entry_member(key, var, "id") =>
                        {
                            Repeat::RouteStack(var.as_str())
                        }
                        _ => Repeat::Other,
                    };
                    (body, repeat)
                }
                Node::When { cond, .. } => match repeat {
                    Repeat::RouteStack(entry) if is_route_arm(cond, entry) => {
                        (Repeat::RouteArm, repeat)
                    }
                    _ => (repeat, repeat),
                },
                Node::Match { some, .. } => match repeat {
                    Repeat::RouteStack(entry) if some.0 == entry => (Repeat::Other, repeat),
                    _ => (repeat, repeat),
                },
                _ => (repeat, repeat),
            };
            let mut child_results = Vec::new();
            for (idx, list) in node.child_lists().enumerate() {
                let child_repeat = if idx == 0 {
                    first_repeat
                } else {
                    second_repeat
                };
                if let Some(found) = branch(list, child_repeat, collections, expanded, file)? {
                    child_results.push(found);
                }
            }
            // Inside a repeat, different entries can reach multiple arms; outside a repeat,
            // mutually exclusive branches of `if`/`match` contribute at most one placement.
            let exclusive_branch = matches!(
                node,
                Node::When { .. } | Node::Match { .. } | Node::MatchArms { .. }
            );
            let arms: Vec<_> = match repeat {
                Repeat::None if exclusive_branch => child_results.into_iter().take(1).collect(),
                _ => child_results,
            };
            for here in here.into_iter().chain(arms) {
                if let Some(first) = seen {
                    let (first_id, second_id) =
                        distinct_placements(&expanded.instances, first.instance, here.instance);
                    let first = first.span(first_id, expanded);
                    let second = here.span(second_id, expanded);
                    let name = here.name;
                    let message = match (first == second).then(|| filling_slot(file, second)).flatten() {
                        Some(slot) => format!("the `{slot}` slot renders this window for `{name}` twice; render its children once"),
                        None => format!("`{name}` has its one window at {first}; remove this second placement"),
                    };
                    return err("type-collection-window", message, second);
                }
                seen = Some(here);
            }
        }
        Ok(seen)
    }

    branch(
        &expanded.root.view,
        Repeat::None,
        collections,
        expanded,
        file,
    )
    .map(|_| ())
}

fn filling_slot(file: &File, child: Span) -> Option<&str> {
    fn find<'a>(nodes: &'a [Node], child: Span, slot: Option<&'a str>) -> Option<&'a str> {
        for node in nodes {
            if node.span() == child
                || matches!(node, Node::Each { list, .. } if list.span() == child)
            {
                return slot;
            }
            let slot = match node {
                Node::Use { name, .. } => Some(name.as_str()),
                _ => slot,
            };
            for children in node.child_lists() {
                if let Some(found) = find(children, child, slot) {
                    return Some(found);
                }
            }
        }
        None
    }
    file.components
        .iter()
        .find_map(|component| find(&component.view, child, None))
}

// If a wrapper was placed twice, the inner use has the same authored range.
fn distinct_placements(instances: &[Instance], first: u32, second: u32) -> (u32, u32) {
    let path = |mut id| {
        let mut path = vec![id];
        while let Some(parent) = instances[id as usize].parent {
            path.push(parent);
            id = parent;
        }
        path
    };
    path(first)
        .iter()
        .rev()
        .zip(path(second).iter().rev())
        .find_map(|(&a, &b)| (a != b).then_some((a, b)))
        .unwrap_or((first, second))
}

pub(super) fn check_write(
    write: &CollectionWrite,
    args: &[Expr],
    scope: &Scope,
    shapes: &Shapes,
    site: Span,
    shadow: impl FnOnce(super::Ref) -> (&'static str, Span),
) -> Result<(), TypeError> {
    let collections = shapes.collections.as_ref().unwrap();
    let Some(decl) = collections.collection(&write.target, write.target_span) else {
        return err(
            "type-write-target",
            format!(
                "`{}` is not a collection here; declare the collection in the file that uses it",
                write.target
            ),
            write.target_span,
        );
    };
    if let Some((binding, _)) = scope.lookup(&write.target) {
        let (kind, declared) = shadow(binding);
        let name = &write.target;
        return err(
            "type-write-target",
            format!("the {kind} `{name}` at {declared} hides the collection `{name}`; rename the {kind}"),
            write.target_span,
        );
    }
    if let Some(served) = &decl.served {
        return err(
            "lower-collection-served-write",
            format!(
                "the rows of `{}` come from `{}`; write to an origin collection",
                decl.name, served.source
            ),
            site,
        );
    }
    if let Some((name, at)) = &write.result {
        if collections.collection(name, *at).is_some()
            || shapes.fns.contains_key(name)
            || shapes.map.contains_key(name)
            || shapes.tagged_enums.contains_key(name)
            || shapes.effects.contains(name)
            || contract_syntax::HOST_COMMANDS.contains(&name.as_str())
            || contract_syntax::scope::STATUS_CALLS.contains(&name.as_str())
            || super::Stdlib::from_name(name).is_some()
        {
            return result_name_error(name, *at);
        }
    }
    if write.op == CollectionOp::Set {
        return check_set(decl, args, scope, shapes, write.op_span);
    }
    let [arg] = args else {
        return err(
            "type-write-argument",
            "give a collection write exactly one argument",
            site,
        );
    };
    if write.op == CollectionOp::Remove {
        let ty = infer(arg, scope, shapes)?;
        return if ty.is_string() {
            Ok(())
        } else {
            err(
                "type-write-remove-key",
                "give `remove` one string key",
                arg.span(),
            )
        };
    }
    let constructor = match arg {
        Expr::Call(shape, fields, at) if shape == &decl.shape => Some((shape, fields, at)),
        _ => None,
    };
    let base = constructor.and_then(|(_, fields, _)| records::base(fields));
    if write.op == CollectionOp::Add
        && (base.is_some()
            || constructor.is_none()
            || !records::is_record_call(&decl.shape, shapes))
    {
        return err(
            "type-write-add-key",
            format!("`add` generates `{}`; give it a `{}(…)` constructor without a key or base row, or use `put` with an explicit key", decl.key, decl.shape),
            base.unwrap_or(arg).span(),
        );
    }
    let Some((shape, fields, at)) = constructor.filter(|_| base.is_none()) else {
        return err(
            "type-write-record",
            format!(
                "give the write a `{}(field=value, …)` constructor",
                decl.shape
            ),
            arg.span(),
        );
    };
    let fields_mode = match write.op {
        CollectionOp::Add => records::Fields::Add(&decl.key),
        _ => records::Fields::Put,
    };
    records::infer_fields(shape, fields, *at, scope, shapes, fields_mode).map(|_| ())
}

// `set(key, field=value, …)` changes the named fields of the row at `key`
// (LLP 1203.001 §3). A refusal of the call as a whole points at `set`.
fn check_set(
    decl: &CollectionDecl,
    args: &[Expr],
    scope: &Scope,
    shapes: &Shapes,
    call: Span,
) -> Result<(), TypeError> {
    let Some((field, _)) = shapes.map[&decl.shape]
        .iter()
        .find(|(name, _)| name != &decl.key)
    else {
        return err(
            "type-write-set-field",
            format!(
                "shape `{}` has no field but its key `{}` for `set` to change",
                decl.shape, decl.key
            ),
            call,
        );
    };
    let form = format!("`{}.set(row.{}, {field}=value)`", decl.name, decl.key);
    let key_error = |at| {
        err(
            "type-write-set-key",
            format!("give `set` the row's string key first: {form}"),
            at,
        )
    };
    match args.first() {
        Some(Expr::NamedArg(_, _, at)) => return key_error(*at),
        None => return key_error(call),
        Some(key) if !infer(key, scope, shapes)?.is_string() => return key_error(key.span()),
        Some(_) => {}
    }
    let fields = &args[1..];
    if let Some(stray) = fields.iter().find(|a| !matches!(a, Expr::NamedArg(..))) {
        return err(
            "type-write-set-field",
            format!("after the key, name each field `set` changes: {form}"),
            stray.span(),
        );
    }
    if fields.is_empty() {
        return err(
            "type-write-set-field",
            format!("name at least one field for `set` to change: {form}"),
            call,
        );
    }
    let mode = records::Fields::Set(&decl.key);
    records::infer_fields(&decl.shape, fields, call, scope, shapes, mode).map(|_| ())
}

/// The width check at its boundary, on a small source whose shape the test
/// widens to `ROW_FIELDS` and one more (the full-width source is
/// `contract/lower/tests/operand_limits.rs`, ignored by default).
#[cfg(test)]
#[test]
fn a_row_past_what_a_field_read_addresses_is_refused_at_its_declaration() {
    use exact_plan::collection::ROW_FIELDS;
    let source = "shape Wide\n  id: string\ncollection wides: Wide key id origin\n  order (id)\ncomponent Wides\n  view\n    column\n      list virtualized=true height=384 estimated-item-height=48\n        for w in wides\n          row height=48\n            text w.id\n";
    let file = contract_syntax::parse(source).unwrap();
    let mut shapes = crate::check(&file, |_| false).unwrap().types.shapes;
    let widen = |shapes: &mut Shapes, count: usize| {
        let row = shapes.map.get_mut("Wide").unwrap();
        row.extend((row.len()..count).map(|at| (format!("f{at}"), Ty::String)));
    };
    widen(&mut shapes, ROW_FIELDS);
    assert!(declare(&file, &shapes).is_ok());
    widen(&mut shapes, ROW_FIELDS + 1);
    let refused = declare(&file, &shapes).unwrap_err();
    assert_eq!(refused.id, "type-collection-width");
    assert_eq!(refused.span, file.collections()[0].shape_span);
}
