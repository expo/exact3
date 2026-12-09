//! Scope and diagnostic helpers shared by the source loader.

use crate::CompileError;
use contract_syntax::scope::{Kind, Scope};
use contract_syntax::{File, Span, UseDecl, UseName};
use std::collections::HashSet;

/// The types the compiler declares for every program, read from the type
/// checker's own declarations of an empty file.
pub(super) fn builtin_types() -> HashSet<String> {
    contract_types::check_declarations(&File::default(), None)
        .map(|shapes| shapes.map.into_keys().collect())
        .unwrap_or_default()
}

/// A call the compiler answers itself: the roster, and the intrinsics the
/// type checker reads before any `fn` (`pending`, `failed`, `path`, `t`).
pub(super) fn compiler_call(name: &str) -> bool {
    exact_plan::Stdlib::from_name(name).is_some()
        || matches!(
            name,
            "pending" | "failed" | "failure" | "current" | "path" | "t" | "formatId"
        )
}

/// A file's own top-level names, by namespace, in source order.
pub(super) fn declarations(file: &File) -> impl Iterator<Item = (Kind, &str)> {
    (file.components.iter().map(|c| (Kind::Component, &*c.name)))
        .chain(file.shapes.iter().map(|s| (Kind::Call, &*s.name)))
        .chain(file.enums.iter().map(|e| (Kind::Call, &*e.name)))
        .chain(file.names.vnext().into_iter().flat_map(|v| {
            v.enum_vocabs
                .keys()
                .map(|name| (Kind::Call, name.as_str()))
                .chain(v.data_decls.iter().map(|d| (Kind::Call, d.name.as_str())))
        }))
        .chain(file.fns.iter().map(|f| (Kind::Call, &*f.name)))
        .chain(file.modules.iter().map(|m| (Kind::Call, &*m.name)))
        .chain(file.styles.iter().map(|s| (Kind::Style, &*s.name)))
        .chain(
            file.decorations
                .iter()
                .map(|s| (Kind::Decoration, &*s.name)),
        )
        .chain(file.atoms.iter().map(|s| (Kind::Atom, &*s.name)))
        .chain(file.keyframes.iter().map(|k| (Kind::Keyframes, &*k.name)))
        .chain(file.timelines.iter().map(|t| (Kind::Timeline, &*t.name)))
}

/// `use A, B from "path"` as a refusal names it.
pub(super) fn described(u: &UseDecl) -> String {
    let names = u
        .names
        .iter()
        .map(|n| n.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    format!("`use {names} from \"{}\"`", u.path)
}

pub(super) fn unknown(u: &UseDecl, n: &UseName, from: &Scope) -> CompileError {
    let mut choices = Vec::new();
    for (kind, label) in [
        (Kind::Component, "components"),
        (Kind::Call, "shapes and functions"),
        (Kind::Style, "styles"),
        (Kind::Decoration, "decorations"),
        (Kind::Atom, "atoms"),
        (Kind::Keyframes, "keyframes"),
        (Kind::Timeline, "timelines"),
    ] {
        let mut names: Vec<_> = from
            .names
            .keys()
            .filter(|(k, _)| *k == kind)
            .map(|(_, name)| format!("`{name}`"))
            .collect();
        names.sort();
        if !names.is_empty() {
            choices.push(format!("{label}: {}", names.join(", ")));
        }
    }
    let available = if choices.is_empty() {
        "this file declares nothing that can be used".to_owned()
    } else {
        format!("available {}", choices.join("; "))
    };
    name_error(
        "contract-use-unknown",
        format!(
            "`{}` declares no component, shape, style, function, keyframes, or timeline `{}`; {available}",
            u.path, n.name
        ),
        n.span,
    )
}

/// A `use` refused because the source it names is unreadable: that source's public name,
/// apart from the importing line the refusal is reported at.
pub(crate) fn unreadable_target(mut error: CompileError, target: Option<String>) -> CompileError {
    if let Some(target) = target {
        error.related = Box::new([crate::RelatedLocation {
            span: Span::at(1, 1, 1, error.span.source_id),
            file: Some(target.into()),
            note: "the source this `use` names is unreadable".into(),
        }]);
    }
    error
}

pub(crate) fn name_error(id: &str, message: String, span: Span) -> CompileError {
    CompileError {
        pass: "use",
        id: id.into(),
        message,
        span,
        file: None,
        related: Box::new([]),
    }
}

pub(super) fn use_error(id: &str, message: String, u: &UseDecl) -> CompileError {
    name_error(id, message, u.span)
}
