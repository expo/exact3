//! What navigation reads of a refused program: the shapes and functions
//! that check on their own, the scope of each name the syntax refused, and
//! each file that parses when the program does not load.

use super::{Definition, Graph, Resolver};
use crate::sources::Sources;
use contract_syntax::*;
use contract_types::{strings::Strings, Scope, Shapes, Types};
use std::{borrow::Cow, collections::BTreeSet, sync::Arc};

/// A name the syntax refused, in the scope it would have been declared in:
/// a component's members, or a file's declarations.
pub(super) struct Shadow {
    name: String,
    /// The component, by its name in the program.
    component: Option<String>,
    /// For a declaration, the file whose references may mean it.
    site: Option<u32>,
}

impl Shadow {
    /// Whether the reference at `span` to `target` may mean the refused name.
    /// A local or parameter shadows it; a field or ID is in no namespace a
    /// refused declaration or member names.
    pub(super) fn hides(&self, span: Span, target: &Definition) -> bool {
        let kind = matches!(
            target.kind,
            "local" | "parameter" | "field" | "id" | "testId" | "provide"
        );
        let scope = match (&self.component, self.site) {
            (Some(component), _) => target.component.as_ref() == Some(component),
            (None, site) => target.component.is_none() && site.is_none_or(|s| s == span.source_id),
        };
        self.name == target.name && !kind && scope
    }
}

/// Each refused name (with the source it was refused in) in its scope in
/// `file`. A member's component is the one declared under that name in that
/// source, or listing it as a members file; the loader may have renamed it.
pub(super) fn shadows(file: &File, hidden: &[(u32, Hidden)]) -> Vec<Shadow> {
    let written = |c: &Component| {
        let identity = c
            .params
            .identity
            .as_deref()
            .and_then(|i| i.rsplit_once('#'));
        identity.map_or(c.name.clone(), |(_, name)| name.to_owned())
    };
    let holds = |c: &Component, source: u32| {
        let members = (c.states.iter().chain(&c.derives).map(|b| b.span))
            .chain(c.actions.iter().map(|a| a.span))
            .chain(c.resources.iter().map(|r| r.span))
            .chain(c.mutations.iter().map(|m| m.span))
            .chain(c.tasks.iter().map(|t| t.span));
        c.span.source_id == source || members.into_iter().any(|s| s.source_id == source)
    };
    let mut all = Vec::new();
    for (source, h) in hidden {
        let Some(written_as) = &h.component else {
            all.push(Shadow {
                name: h.name.clone(),
                component: None,
                site: Some(*source),
            });
            continue;
        };
        let named: Vec<&Component> = (file.components.iter())
            .filter(|c| written(c) == *written_as)
            .collect();
        // With none of its members left to say which, every component
        // written under the name.
        let held: Vec<&Component> = named
            .iter()
            .copied()
            .filter(|c| holds(c, *source))
            .collect();
        for c in if held.is_empty() { named } else { held } {
            all.push(Shadow {
                name: h.name.clone(),
                component: Some(c.name.clone()),
                site: None,
            });
        }
    }
    all
}

/// The shapes, functions, and static `data` declarations that check: one a refusal is in is left
/// out and the check run again, so a reference to it has no edge and the rest keep theirs. A
/// refusal in none of them is the route table's, and the rest are checked without it. A `t(…)` is
/// checked against `strings`, the app's tables. With them, where each one left out is declared: a
/// declaration of its name that checks is another's, so it has no type of its own.
pub(super) fn declared(file: &File, strings: &Option<Arc<Strings>>) -> (Shapes, Vec<Span>) {
    enum Out {
        Shape(usize, ShapeDecl),
        Fn(usize, FnDecl),
        Data(usize, contract_syntax::ast::vnext::DataDecl),
    }
    let mut file = Cow::Borrowed(file);
    let mut left_out = Vec::new();
    loop {
        let error = match contract_types::check_declarations(&file, strings.clone()) {
            Ok(shapes) => return (shapes, left_out),
            Err(error) => error,
        };
        // The last shape, function, or `data` declared before the refusal.
        let (at, source) = ((error.span.line, error.span.col), error.span.source_id);
        let before = |span: Span| {
            (span.source_id == source && (span.line, span.col) <= at)
                .then_some((span.line, span.col))
        };
        let shape = (file.shapes.iter().enumerate())
            .filter_map(|(i, s)| Some((before(s.span)?, 0u8, i)))
            .max();
        let function = (file.fns.iter().enumerate())
            .filter_map(|(i, f)| Some((before(f.span)?, 1u8, i)))
            .max();
        let data = (file.data_decls().iter().enumerate())
            .filter_map(|(i, d)| Some((before(d.span)?, 2u8, i)))
            .max();
        let out =
            [shape, function, data]
                .into_iter()
                .flatten()
                .max()
                .map(|(_, kind, i)| match kind {
                    0 => Out::Shape(i, file.to_mut().shapes.remove(i)),
                    1 => Out::Fn(i, file.to_mut().fns.remove(i)),
                    _ => Out::Data(i, file.to_mut().names.vnext_mut().data_decls.remove(i)),
                });
        if let Some(out) = out {
            let again = contract_types::check_declarations(&file, strings.clone()).err();
            let same = again.is_some_and(|e| {
                (e.id, e.span, &e.message) == (error.id, error.span, &error.message)
            });
            if !same {
                left_out.push(match &out {
                    Out::Shape(_, shape) => shape.span,
                    Out::Fn(_, function) => function.span,
                    Out::Data(_, data) => data.span,
                });
                continue;
            }
            // Not where the refusal is: put back.
            match out {
                Out::Shape(i, shape) => file.to_mut().shapes.insert(i, shape),
                Out::Fn(i, function) => file.to_mut().fns.insert(i, function),
                Out::Data(i, data) => file.to_mut().names.vnext_mut().data_decls.insert(i, data),
            }
        }
        if file.routes.is_none() {
            return (Shapes::default(), left_out);
        }
        file.to_mut().routes = None;
    }
}

/// Each source that parses, resolved on its own and unchecked: what a program
/// that does not load still declares, with no edge from one file to another.
pub(super) fn file_by_file(
    sources: &Sources,
    strings: &Option<Arc<Strings>>,
    editor: bool,
) -> Graph {
    let mut graph = Graph {
        editor,
        ..Graph::default()
    };
    let mut read = BTreeSet::new();
    for (id, (path, text)) in sources.paths().iter().zip(&sources.texts).enumerate() {
        // A file two lines named, each read anew; a package's module
        // declaration is JSON.
        if !read.insert(path) || path.extension().is_some_and(|e| e == "json") {
            continue;
        }
        let (mut file, hidden) = match parse_source_partial(text, id as u32) {
            Ok(file) => (file, Vec::new()),
            Err(Partial {
                file: Some(file),
                hidden,
                ..
            }) => (*file, hidden),
            Err(_) => continue,
        };
        // A members file's block holds members of a component declared in
        // another file.
        let members = file.members.take().map(|block| {
            file.components.push(block);
            file.components.len() - 1
        });
        let (shapes, left_out) = declared(&file, strings);
        let types = Types {
            shapes,
            components: Vec::new(),
        };
        let hidden: Vec<_> = hidden.into_iter().map(|h| (id as u32, h)).collect();
        graph.index.clear();
        graph.alone = Some(id as u32);
        graph.ids.clear();
        graph.ambiguous.clear();
        graph.hidden = shadows(&file, &hidden);
        let aliases = super::types::aliases(&types.shapes, editor);
        let mut r = Resolver {
            file: &file,
            types: &types,
            aliases: &aliases,
            typed: false,
            left_out,
            whole: false,
            members,
            graph,
            component: None,
            scope: Scope::default(),
            locals: Vec::new(),
            owner: None,
        };
        r.declarations();
        r.file(None);
        graph = r.graph;
    }
    graph
}
