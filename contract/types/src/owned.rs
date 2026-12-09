//! Component-owned requests at their uses (LLP 1191 S4b): what a child may
//! own depends on where it is used, which only the expanded root shows.

use super::{File, Sink, TypeError, Types};

/// A route's screen in an outlet asks its host's source once for each
/// visit; a use of that component anywhere else would own a row of the
/// host's one answer per use (`check_children` refuses that for any other
/// child). Refused at each such use.
pub(crate) fn host_rows_by_placement(
    file: &File,
    types: &Types,
    expanded: &contract_syntax::Expanded,
    sink: &mut Sink,
) {
    for row in &expanded.owned {
        if !types.shapes.route_components.contains(&row.component) {
            continue;
        }
        let Some(r) = (expanded.root.resources.iter()).find(|r| r.name == row.name) else {
            continue;
        };
        // A device fact holds no app data and opens no request: a row of it
        // per use is allowed here as `check_children` allows it in any child.
        if !exact_plan::host_owned_source(&r.source) || contract_syntax::inline::device_fact(r) {
            continue;
        }
        let (root, name) = (&file.components[0].name, &row.component);
        let resource = r.name.split('#').next().unwrap_or_default();
        sink.push(TypeError {
            id: "type-child-resource",
            message: format!(
                "`{}` is the host's, one answer for the app, and `{name}` is used here outside a route's `outlet`, where each use would own a row of it: render `{name}` only through `routes`, or declare `resource {resource} = {}(…)` in `{root}` and pass `{name}` its value as a prop",
                r.source, r.source
            ),
            span: row.span,
        });
    }
}
