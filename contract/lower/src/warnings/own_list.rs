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
use contract_syntax::{Expr, FnDecl, Node};
use contract_types::{infer, Ref, Scope, Shapes, Ty};
use std::collections::{BTreeSet, HashMap};

/// Depth-independent bottom-up fixed-point `fn` walk summaries (`LLP 1229.004` D3.3):
/// `walks[(fn_idx, param_idx)] == true` iff `fns[fn_idx]` walks its `param_idx`-th
/// parameter directly via `WALKS` or transitively through any chain of helper `fn` calls.
struct WalkMemo<'a> {
    fns: &'a [FnDecl],
    by_name: HashMap<&'a str, usize>,
    /// Fixed-point summary table indexed by `[fn_idx][param_idx]`.
    walks: Vec<Vec<bool>>,
}

impl<'a> WalkMemo<'a> {
    fn new(fns: &'a [FnDecl]) -> Self {
        let mut by_name = HashMap::with_capacity(fns.len());
        for (i, f) in fns.iter().enumerate() {
            by_name.entry(f.name.as_str()).or_insert(i);
        }
        let mut walks: Vec<Vec<bool>> = fns.iter().map(|f| vec![false; f.params.len()]).collect();
        // Fixed-point iteration converges in at most `total_params + 1` steps (strictly monotone).
        let mut changed = true;
        while changed {
            changed = false;
            for (fn_idx, f) in fns.iter().enumerate() {
                for (param_idx, p) in f.params.iter().enumerate() {
                    if walks[fn_idx][param_idx] {
                        continue;
                    }
                    if Self::expr_walks_param(&f.body, &p.name, fns, &by_name, &walks) {
                        walks[fn_idx][param_idx] = true;
                        changed = true;
                    }
                }
            }
        }
        Self {
            fns,
            by_name,
            walks,
        }
    }

    fn expr_walks_param(
        e: &Expr,
        name: &str,
        fns: &[FnDecl],
        by_name: &HashMap<&str, usize>,
        walks: &[Vec<bool>],
    ) -> bool {
        if let Expr::Call(callee, args, _) = e {
            if WALKS.contains(&callee.as_str()) {
                if args
                    .first()
                    .is_some_and(|a| matches!(a, Expr::Ident(n, _) if n == name))
                {
                    return true;
                }
            } else if let Some(&fn_idx) = by_name.get(callee.as_str()) {
                let param_len = fns[fn_idx].params.len();
                for (i, arg) in args.iter().take(param_len).enumerate() {
                    if matches!(arg, Expr::Ident(n, _) if n == name) && walks[fn_idx][i] {
                        return true;
                    }
                }
            }
        }
        e.scoped_operands().any(|(x, binds)| {
            !binds.contains(name) && Self::expr_walks_param(x, name, fns, by_name, walks)
        })
    }

    /// The receiver as written when `e` walks one: a roster walk's first
    /// argument, or an argument a `fn` walks, as its parameter.
    fn walked<'e>(&self, e: &'e Expr) -> Vec<(&'e Expr, String)> {
        let Expr::Call(name, args, _) = e else {
            return Vec::new();
        };
        if WALKS.contains(&name.as_str()) {
            let how = if contract_syntax::idioms::is_method(name) {
                format!("`.{name}`")
            } else {
                format!("`{name}(…)`")
            };
            return args.first().map(|a| (a, how)).into_iter().collect();
        }
        let Some(&fn_idx) = self.by_name.get(name.as_str()) else {
            return Vec::new();
        };
        let param_len = self.fns[fn_idx].params.len();
        let mut out = Vec::new();
        for (i, a) in args.iter().take(param_len).enumerate() {
            if self.walks[fn_idx][i] {
                out.push((a, format!("`{name}(…)`")));
            }
        }
        out
    }
}

struct Own<'a> {
    walks: WalkMemo<'a>,
    shapes: &'a Shapes,
    /// The file's own shapes: a router's tabs are records too, but each of
    /// their rows is a screen.
    declared: BTreeSet<&'a str>,
    seen: BTreeSet<(u32, u32, u32, u32)>,
    out: Vec<LowerError>,
}

impl Own<'_> {
    /// The walks `e` makes of a list in `rows` (each enclosing `for`'s list
    /// as written, and the name it starts from).
    fn expr(&mut self, e: &Expr, rows: &[(String, String)]) {
        for (receiver, how) in self.walks.walked(e) {
            let Some((list, _)) = path(receiver) else {
                continue;
            };
            if rows.iter().any(|(l, _)| *l == list) {
                let span = e.span();
                if self
                    .seen
                    .insert((span.source_id, span.line, span.col, span.end_col))
                {
                    self.out.push(LowerError {
                        id: "lower-row-own-list",
                        message: format!(
                            "each row of `{list}` walks `{list}` ({how}), so a row's work grows with the list: an update walks every row times every item, and past 65,536 list steps the row's binding is unset; count what a row needs once, in the data module, giving each row the field it reads (an offset, a position)"
                        ),
                        span,
                    });
                }
            }
        }
        for (x, binds) in e.scoped_operands() {
            let binds: Vec<&str> = binds.iter().collect();
            self.expr(x, &without(rows, &binds));
        }
    }

    fn nodes(&mut self, nodes: &[Node], scope: &Scope, rows: &[(String, String)]) {
        for node in nodes {
            match node {
                Node::Element {
                    positional,
                    attrs,
                    children,
                    ..
                } => {
                    for e in positional.iter().chain(attrs.iter().map(|a| &a.value)) {
                        self.expr(e, rows);
                    }
                    self.nodes(children, scope, rows);
                }
                Node::When {
                    cond,
                    then,
                    otherwise,
                    ..
                } => {
                    self.expr(cond, rows);
                    self.nodes(then, scope, rows);
                    self.nodes(otherwise, scope, rows);
                }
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
                Node::MatchArms {
                    subject,
                    outcome,
                    arms,
                    ..
                } => {
                    self.expr(subject, rows);
                    if let Some(o) = outcome {
                        if let Some(g) = &o.gate {
                            self.expr(g, rows);
                        }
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
                Node::WithStyle { attrs, body, .. } => {
                    for a in attrs {
                        self.expr(&a.value, rows);
                    }
                    self.nodes(body, scope, rows);
                }
                Node::Section {
                    attrs, when, body, ..
                } => {
                    for a in attrs {
                        self.expr(&a.value, rows);
                    }
                    if let Some(w) = when {
                        self.expr(w, rows);
                    }
                    self.nodes(body, scope, rows);
                }
                Node::Use { args, children, .. } => {
                    for a in args {
                        self.expr(&a.value, rows);
                    }
                    self.nodes(children, scope, rows);
                }
                Node::Children { .. } | Node::Empty(_) | Node::Hole(_) | Node::Slot { .. } => {}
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
    let root = &checked.expanded.root;
    let Some(types) = checked.types.components.first() else {
        return Vec::new();
    };
    let mut own = Own {
        walks: WalkMemo::new(&checked.file.fns),
        shapes: &checked.types.shapes,
        declared: checked
            .file
            .shapes
            .iter()
            .map(|s| s.name.as_str())
            .collect(),
        seen: BTreeSet::new(),
        out: Vec::new(),
    };
    let scope = checked.types.component_scope(root, types);
    own.nodes(&root.view, &scope, &[]);
    own.out
}

#[cfg(test)]
mod tests {
    use super::own_list;
    use std::time::Instant;

    #[test]
    fn four_level_helper_diamond_is_memoized_and_fast() {
        // 4-level helper diamond (fanout 6 per level, 2 params each): un-memoized
        // traversal scales exponentially with DEPTH and fanout, whereas memoized
        // `(fn_idx, param_idx, depth)` summaries finish in a few milliseconds.
        let mut src = String::from(
            "shape Row { id: number }\n\
             fn f3(xs: Row[], n: number): number = (n + 1) + (n + 2) + xs.filter(r => r.id < n).length\n\
             fn f2(xs: Row[], n: number): number = f3(xs, n + 1) + f3(xs, n + 2) + f3(xs, n + 3) + f3(xs, n + 4) + f3(xs, n + 5) + f3(xs, n + 6) + f3(xs, n + 7) + f3(xs, n + 8)\n\
             fn f1(xs: Row[], n: number): number = f2(xs, n + 1) + f2(xs, n + 2) + f2(xs, n + 3) + f2(xs, n + 4) + f2(xs, n + 5) + f2(xs, n + 6) + f2(xs, n + 7) + f2(xs, n + 8)\n\
             fn f0(xs: Row[], n: number): number = f1(xs, n + 1) + f1(xs, n + 2) + f1(xs, n + 3) + f1(xs, n + 4) + f1(xs, n + 5) + f1(xs, n + 6) + f1(xs, n + 7) + f1(xs, n + 8)\n\
             component App {\n\
               state rows: Row[] = []\n\
               view {\n\
                 column {\n\
                   for row, i in rows key=row.id {\n",
        );
        for k in 0..8 {
            src.push_str(&format!(
                "                     text(`${{f0(rows, i + {k})}}`)\n"
            ));
        }
        src.push_str(
            "                   }\n                 }\n               }\n             }\n",
        );

        let file = contract_syntax::parse(&src).expect("parse diamond fixture");
        let checked = contract_types::check(&file, |_| false).expect("typecheck diamond fixture");
        let t0 = Instant::now();
        let warnings = own_list(&checked);
        let elapsed = t0.elapsed();
        assert_eq!(warnings.len(), 8, "every row call site must still warn");
        assert!(
            warnings.iter().all(|w| w.id == "lower-row-own-list"),
            "unexpected warning ids: {warnings:?}"
        );
        assert!(
            elapsed.as_millis() <= 25,
            "own_list took {} ms on a 4-level helper diamond (expected <= 25 ms)",
            elapsed.as_millis()
        );
    }
}
