//! `lower-row-own-list` (LLP 1017.003 D3): a row whose binding walks the
//! list its own `for` iterates (`tokens.slice(0, i)` in `for t, i in
//! tokens`), directly or through a `fn` that walks its parameter. Each row's
//! work grows with the list, so an update walks rows × items, and the list
//! step bound is per evaluation: such a binding passes every list the app
//! was tried with and is unset on a longer one. `lower-row-lookup` names a
//! row that searches another list. As there, only a list of the file's records
//! is named: a list of strings is most often a short set of choices.

use super::{path, WALKS};
use crate::LowerError;
use contract_syntax::{Expr, FnDecl, Node, Span};
use contract_types::{infer, Ref, Scope, Shapes, Ty};
use std::collections::{BTreeMap, BTreeSet};

/// How deep a `fn` calling a `fn` is followed to a walk of its parameter.
const DEPTH: usize = 4;

struct Own<'a> {
    fns: &'a [FnDecl],
    walked: BTreeMap<(usize, usize), Vec<usize>>,
    shapes: &'a Shapes,
    /// The file's own shapes: a router's tabs are records too, but each of
    /// their rows is a screen.
    declared: BTreeSet<&'a str>,
    seen: BTreeSet<Span>,
    out: Vec<LowerError>,
}

impl Own<'_> {
    /// Argument positions walked by this call. A short call chain can reach a
    /// walk past a longer chain's limit, so key by function and remaining depth.
    fn receivers(&mut self, name: &str, depth: usize) -> &[usize] {
        if WALKS.contains(&name) {
            return &[0];
        }
        if depth == 0 {
            return &[];
        }
        let Some(i) = self.fns.iter().position(|f| f.name == name) else {
            return &[];
        };
        let key = (i, depth);
        if !self.walked.contains_key(&key) {
            let f = &self.fns[i];
            let indices = f
                .params
                .iter()
                .enumerate()
                .filter_map(|(i, p)| self.walks(&f.body, &p.name, depth - 1).then_some(i))
                .collect();
            let previous = self.walked.insert(key, indices);
            debug_assert!(previous.is_none());
        }
        &self.walked[&key]
    }

    fn walks(&mut self, e: &Expr, param: &str, depth: usize) -> bool {
        if let Expr::Call(name, args, _) = e {
            if self
                .receivers(name, depth)
                .iter()
                .any(|&i| matches!(args.get(i), Some(Expr::Ident(n, _)) if n == param))
            {
                return true;
            }
        }
        e.scoped_operands()
            .any(|(x, binds)| !binds.contains(param) && self.walks(x, param, depth))
    }

    fn expr(&mut self, e: &Expr, rows: &[(String, String)]) {
        if rows.is_empty() {
            return;
        }
        if let Expr::Call(name, args, span) = e {
            let list = self
                .receivers(name, DEPTH)
                .iter()
                .filter_map(|&i| path(args.get(i)?))
                .find(|(list, _)| rows.iter().any(|(l, _)| l == list));
            if let Some((list, _)) = list {
                if self.seen.insert(*span) {
                    let how = if WALKS.contains(&name.as_str())
                        && contract_syntax::idioms::is_method(name)
                    {
                        format!("`.{name}`")
                    } else {
                        format!("`{name}(…)`")
                    };
                    self.out.push(LowerError {
                        id: "lower-row-own-list",
                        message: format!(
                            "each row of `{list}` walks `{list}` ({how}), so a row's work grows with the list: an update walks every row times every item, and past 65,536 list steps the row's binding is unset; count what a row needs once, in the data module, giving each row the field it reads (an offset, a position)"
                        ),
                        span: *span,
                    });
                }
            }
        }
        for (x, binds) in e.scoped_operands() {
            if binds.is_empty() {
                self.expr(x, rows);
            } else {
                self.expr(x, &without(rows, &binds.iter().collect::<Vec<_>>()));
            }
        }
    }

    fn nodes(&mut self, nodes: &[Node], scope: &Scope, rows: &[(String, String)]) {
        for node in nodes {
            match node {
                Node::Each {
                    var,
                    index,
                    list,
                    body,
                    ..
                } => {
                    self.expr(list, rows);
                    let item = match infer(list, scope, self.shapes) {
                        Ok(Ty::List(t) | Ty::BoundedList(t, _)) => *t,
                        _ => Ty::Unknown,
                    };
                    let records =
                        matches!(&item, Ty::Record(n) if self.declared.contains(n.as_str()));
                    let mut binds = vec![var.as_str()];
                    binds.extend(index.as_deref());
                    let mut inner = without(rows, &binds);
                    // A list named by the row's own variable is another list.
                    if let Some((l, root)) =
                        path(list).filter(|(_, r)| records && !binds.contains(r))
                    {
                        inner.push((l, root.to_string()));
                    }
                    let mut within = scope.clone();
                    within.push_each(var, index.as_deref(), item);
                    self.nodes(body, &within, &inner);
                }
                Node::Match {
                    subject,
                    some,
                    none,
                    ..
                } => {
                    self.expr(subject, rows);
                    let bound = match infer(subject, scope, self.shapes) {
                        Ok(Ty::Option(t)) => *t,
                        _ => Ty::Unknown,
                    };
                    let mut within = scope.clone();
                    within.push_region(Some((some.0.clone(), Ref::Bound(0), bound)));
                    self.nodes(&some.1, &within, &without(rows, &[some.0.as_str()]));
                    let mut none_scope = scope.clone();
                    none_scope.push_region(None);
                    self.nodes(none, &none_scope, rows);
                }
                Node::MatchArms { arms, .. } => {
                    for e in node.exprs() {
                        self.expr(e, rows);
                    }
                    for arm in arms {
                        let mut within = scope.clone();
                        within.push_region(None);
                        let names: Vec<&str> = arm
                            .pattern
                            .bindings()
                            .iter()
                            .filter(|b| b.as_str() != "_")
                            .map(String::as_str)
                            .collect();
                        let binds: Vec<_> = names
                            .iter()
                            .enumerate()
                            .map(|(i, &b)| (b.to_owned(), Ref::Local(i as u32), Ty::Unknown))
                            .collect();
                        if !binds.is_empty() {
                            within.push(binds);
                        }
                        self.nodes(&arm.body, &within, &without(rows, &names));
                    }
                }
                Node::Let {
                    name, value, body, ..
                } => {
                    self.expr(value, rows);
                    let ty = infer(value, scope, self.shapes).unwrap_or(Ty::Unknown);
                    let mut within = scope.clone();
                    within.push(vec![(name.clone(), Ref::Local(0), ty)]);
                    self.nodes(body, &within, &without(rows, &[name.as_str()]));
                }
                Node::Section {
                    attrs, when, body, ..
                } => {
                    for e in attrs.iter().map(|a| &a.value).chain(when) {
                        self.expr(e, rows);
                    }
                    self.nodes(body, scope, rows);
                }
                _ => {
                    for e in node.exprs() {
                        self.expr(e, rows);
                    }
                    for children in node.child_lists() {
                        self.nodes(children, scope, rows);
                    }
                }
            }
        }
    }
}

/// `rows` less the lists a name in `binds` now shadows.
fn without(rows: &[(String, String)], binds: &[&str]) -> Vec<(String, String)> {
    rows.iter()
        .filter(|(_, root)| !binds.contains(&root.as_str()))
        .cloned()
        .collect()
}

/// `lower-row-own-list`'s sites in the expanded root's view.
pub(super) fn own_list(checked: &contract_types::Checked<'_>) -> Vec<LowerError> {
    let file = checked.file;
    if file.shapes.is_empty() {
        return Vec::new();
    }
    let root = &checked.expanded.root;
    let Some(types) = checked.types.components.first() else {
        return Vec::new();
    };
    let mut own = Own {
        fns: &file.fns,
        walked: BTreeMap::new(),
        shapes: &checked.types.shapes,
        declared: file.shapes.iter().map(|s| s.name.as_str()).collect(),
        seen: BTreeSet::new(),
        out: Vec::new(),
    };
    let scope = checked.types.component_scope(root, types);
    own.nodes(&root.view, &scope, &[]);
    own.out
}
