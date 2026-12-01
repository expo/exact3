//! Action bodies: assignments, commands, `send`, `refresh`, `if`/`else` and
//! `match` (LLP 1017 P2), and `let` (LLP 1035.005.000 D2). A branch is a
//! forward jump over the arm not taken, as the ternary and the inline
//! `match` are in `expr.rs`; a `match` binds a local for its `some` block,
//! and a `let` binds one for the rest of its block, dropped where the
//! block ends. A call is its callee's statements in a block of their own
//! (LLP 1089 D8). Still no loops or recursion; a body always terminates
//! (LLP 1005 §2).

use crate::{expr, LowerError, Lowerer};
use contract_syntax::{Expr, Node, Span, Stmt};
use contract_types::{Ref, Scope, Ty};
use exact_plan::asm::Asm;
use exact_plan::Opcode;
use std::collections::BTreeSet;

impl Lowerer<'_> {
    /// The slot a state's or a mutation's name writes.
    pub(crate) fn slot_named(&self, name: &str) -> exact_plan::SlotsId {
        match self
            .slot_names
            .get(name)
            .expect("the type pass resolved it")
        {
            Ok(si) => self.slots[*si],
            Err(mi) => self.mutation_slots[*mi],
        }
    }

    /// Lower a block of statements in `scope`. Each `let` is evaluated once
    /// where it stands and read from the locals stack by the statements
    /// after it; the block drops its locals before control leaves it.
    pub(crate) fn block(
        &mut self,
        asm: &mut Asm,
        stmts: &[Stmt],
        scope: &Scope,
        locals: &mut u16,
    ) -> Result<(), LowerError> {
        let mut scope = scope.clone();
        let mut bound = 0;
        for stmt in stmts {
            if let Stmt::Let { name, expr, .. } = stmt {
                let ty = expr::compile(self, asm, expr, &scope, locals)?;
                asm.bind_local();
                let at = crate::next_local(locals, expr.span())?;
                scope.push(vec![(name.clone(), Ref::Local(u32::from(at)), ty)]);
                bound += 1;
                continue;
            }
            self.stmt(asm, stmt, &scope, locals)?;
        }
        for _ in 0..bound {
            *locals -= 1;
            asm.drop_local();
        }
        Ok(())
    }

    fn stmt(
        &mut self,
        asm: &mut Asm,
        stmt: &Stmt,
        scope: &Scope,
        locals: &mut u16,
    ) -> Result<(), LowerError> {
        let root = self.root;
        match stmt {
            Stmt::Let { .. } => unreachable!("bound by the block"),
            Stmt::Assign { target, expr, span } => {
                let have = expr::compile(self, asm, expr, scope, locals)?;
                if let Some(Ok(si)) = self.slot_names.get(target.as_str()).copied() {
                    if let Some(want) = self.types.components[0].slots.get(si) {
                        crate::tagged_enums::coerce_id(asm, &have, want);
                    }
                }
                if let Some(sites) = &mut self.sites {
                    sites.writes.push((u64::from(asm.position()), *span));
                }
                asm.store_slot(self.slot_named(target));
            }
            Stmt::Send {
                target,
                source,
                args,
                span,
                ..
            } => {
                let activity = matches!(
                    source.as_str(),
                    "startActivity" | "updateActivity" | "endActivity"
                );
                let declared_params = self.source_params.get(source.as_str()).cloned();
                let mut types = Vec::new();
                for (i, arg) in args.iter().enumerate() {
                    let ty = expr::compile(self, asm, arg, scope, locals)?;
                    if let Some(want) = declared_params.as_ref().and_then(|ps| ps.get(i)) {
                        crate::tagged_enums::coerce_id(asm, &ty, want);
                    }
                    if activity {
                        let ty = contract_types::activity_option_type(source, i).unwrap_or(ty);
                        types.push(self.ty_id(&ty)?.0.to_string());
                    }
                }
                if activity {
                    let descriptor = self.b.str(&types.join(","));
                    asm.str(descriptor);
                }
                let m = self.mutations[self.mutation_names[target.as_str()]];
                let source = self.b.str(source);
                let count = args.len() + usize::from(activity);
                asm.send(m, source, arguments(count, *span)?);
            }
            Stmt::Refresh { target, .. } => {
                let r = self.resources[root
                    .resources
                    .iter()
                    .position(|r| &r.name == target)
                    .unwrap()];
                asm.refresh(r);
            }
            // A call (LLP 1089 D8): its callee's statements, its parameters'
            // `let`s first, as a block of their own, whose locals drop before
            // the next statement. No call opcode: the plan never sees one.
            Stmt::Call { body, .. } => self.block(asm, body, scope, locals)?,
            // Hosts receive records positionally, so the field names are sent
            // as arguments: `observe(name, Shape(a=x), sev)` becomes
            // `name, sev, "a", x`, and `observeAttributes(Shape(a=x))` becomes `"a", x`.
            Stmt::Command { args, span, .. }
                if self
                    .origin
                    .as_ref()
                    .is_some_and(|origin| origin.has_write(*span)) =>
            {
                self.origin_write(asm, args, *span, scope, *locals)?;
            }
            Stmt::Command { name, args, .. }
                if name == "observe" || name == "observeAttributes" =>
            {
                let (mut flat, record) = if name == "observe" {
                    let severity = args
                        .get(2)
                        .cloned()
                        .unwrap_or_else(|| Expr::Str("info".into(), args[0].span()));
                    (vec![args[0].clone(), severity], args.get(1))
                } else {
                    (Vec::new(), args.first())
                };
                if let Some(Expr::Call(_, fields, _)) = record {
                    for field in fields {
                        if let Expr::NamedArg(key, value, span) = field {
                            flat.push(Expr::Str(key.clone(), *span));
                            flat.push(value.as_ref().clone());
                        }
                    }
                }
                for arg in &flat {
                    expr::compile_or_none(self, asm, Some(arg), scope, locals)?;
                }
                let name = self.b.str(name);
                let at = args.first().map(Expr::span).unwrap_or_default();
                asm.command(name, arguments(flat.len(), at)?);
            }
            Stmt::Command { name, args, span } => {
                // Said beside the rest, not in their place: a design's own
                // refusal (an axis declared twice) comes first.
                if name == "setMode" {
                    if let Err(e) = crate::theme::set_mode_args(args, *span) {
                        self.push(e);
                    }
                }
                if name == "share" {
                    share_pictures(&self.root.view, args)?;
                }
                crate::frames::check_command(&self.root.view, name, args)?;
                let iframe = name == "postMessage"
                    && !matches!(args.get(1), Some(Expr::Str(target, _)) if self.canvas_targets.contains(target));
                let args = expr::command_args(name, args);
                for arg in &args {
                    expr::compile_or_none(self, asm, *arg, scope, locals)?;
                }
                // An absent iframe must drop, never enter the canvas's pending queue.
                if iframe {
                    expr::compile_or_none(
                        self,
                        asm,
                        Some(&Expr::Str("iframe".into(), *span)),
                        scope,
                        locals,
                    )?;
                }
                let name = self.b.str(name);
                asm.command(name, arguments(args.len() + usize::from(iframe), *span)?);
            }
            Stmt::If {
                cond,
                then,
                otherwise,
                ..
            } => {
                expr::compile(self, asm, cond, scope, locals)?;
                let els = asm.label();
                let end = asm.label();
                asm.jump_if_false(els);
                self.block(asm, then, scope, locals)?;
                asm.jump(end);
                asm.place(els);
                self.block(asm, otherwise, scope, locals)?;
                asm.place(end);
            }
            Stmt::Match {
                subject,
                some,
                none,
                ..
            } => {
                let bound_ty = match expr::compile(self, asm, subject, scope, locals)? {
                    Ty::Option(t) => *t,
                    _ => Ty::Unknown,
                };
                let is_none = asm.label();
                let end = asm.label();
                asm.jump_if_none(is_none);
                asm.simple(Opcode::Unwrap);
                asm.bind_local();
                let index = crate::next_local(locals, subject.span())?;
                let mut inner = scope.clone();
                inner.push(vec![(
                    some.0.clone(),
                    Ref::Local(u32::from(index)),
                    bound_ty,
                )]);
                self.block(asm, &some.1, &inner, locals)?;
                *locals -= 1;
                asm.drop_local();
                asm.jump(end);
                asm.place(is_none);
                asm.simple(Opcode::Pop);
                self.block(asm, none, scope, locals)?;
                asm.place(end);
            }
        }
        Ok(())
    }
}

/// `share(files=["#id"])` (LLP 1125 D12): a literal `#id` that no element of
/// the whole expanded view carries is refused here. Where some element's id
/// is computed, or a node is not expanded or draws elements of its own
/// (Markdown's headings), any id may exist, and the runner refuses a
/// missing one into the journal when the share runs.
fn share_pictures(view: &[Node], args: &[Expr]) -> Result<(), LowerError> {
    let wanted: Vec<(&str, Span)> = args
        .iter()
        .filter_map(|a| match a {
            Expr::NamedArg(n, value, _) if n == "files" => match value.as_ref() {
                Expr::List(items, _) => Some(items),
                _ => None,
            },
            _ => None,
        })
        .flatten()
        .filter_map(|item| match item {
            Expr::Str(s, at) => s.strip_prefix('#').map(|id| (id, *at)),
            _ => None,
        })
        .collect();
    if wanted.is_empty() {
        return Ok(());
    }
    let mut ids = BTreeSet::new();
    let mut stack: Vec<&Node> = view.iter().collect();
    while let Some(node) = stack.pop() {
        match node {
            Node::Element {
                tag,
                attrs,
                children,
                ..
            } => {
                if tag == "markdown" {
                    return Ok(());
                }
                match attrs
                    .iter()
                    .rev()
                    .find(|a| a.name == "id")
                    .map(|a| &a.value)
                {
                    Some(Expr::Str(id, _)) => {
                        ids.insert(id.as_str());
                    }
                    Some(_) => return Ok(()),
                    None => {}
                }
                stack.extend(children);
            }
            Node::When {
                then, otherwise, ..
            } => stack.extend(then.iter().chain(otherwise)),
            Node::Each { body, .. } => stack.extend(body),
            Node::Match { some, none, .. } => stack.extend(some.1.iter().chain(none)),
            Node::Use { .. } | Node::Children { .. } => return Ok(()),
        }
    }
    match wanted.into_iter().find(|(id, _)| !ids.contains(id)) {
        Some((id, at)) => crate::err(
            "lower-share-picture",
            format!("`files=[\"#{id}\"]` names no element: nothing in the view has `id=\"{id}\"`, so there is no element to draw. Give the element to share `id=\"{id}\"`"),
            at,
        ),
        None => Ok(()),
    }
}

pub(crate) fn canvas_targets(nodes: &[Node]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for node in Node::walk(nodes) {
        let Node::Element { tag, attrs, .. } = node else {
            continue;
        };
        if tag == "canvas" {
            for a in attrs.iter().filter(|a| a.name == "surface") {
                if let Expr::Ident(name, _) | Expr::Call(name, _, _) = &a.value {
                    out.insert(name.clone());
                }
            }
        }
    }
    out
}

/// A send's or command's argument count as its operand, refused at `span`.
fn arguments(count: usize, span: Span) -> Result<u16, LowerError> {
    crate::operand(count, span, |most| {
        format!("this passes {count} arguments, past the {most} one instruction carries: pass a record or a list instead")
    })
}
