//! A handler attribute: its action named, its arity and payload types
//! checked against the event (LLP 1006 §8, LLP 1017 P1b), its bound
//! arguments lowered.
use crate::{err, operand, LowerError, Lowerer};
use contract_syntax::{Attr, Expr, Span};
use contract_types::{Ref, Scope, Ty};
use exact_plan::asm::Asm;
use exact_plan::{ActionsId, Code, EventKind, SlotsId, TypeKind, TypesId};

/// `toggle` written on an element with no `popover`. HTML fires `toggle` at
/// a popover as it opens or closes, never at the button that opens it, and
/// every host dispatches it only to an element with `popover`, so here the
/// handler would never run. On a `button` it would also cost the button
/// its native face: a native button takes no `toggle` (LLP 1069.011 D5).
pub(crate) fn unheard_toggle(tag: &str, attrs: &[Attr], a: &Attr) -> Option<LowerError> {
    if a.name != "toggle" || attrs.iter().any(|a| a.name == "popover") {
        return None;
    }
    let instead = if tag == "dialog" {
        "a `dialog` says it closed with `close`"
    } else {
        "to act when it is pressed, use `press`"
    };
    Some(LowerError {
        id: "lower-handler-tag",
        message: format!("`toggle` fires at a popover as it opens or closes (HTML's `ToggleEvent`), never at the button that opens it, and this `{tag}` has no `popover`, so its `toggle` would never run. Write `toggle=` on the element with `popover` (its `newState` says which way it went); {instead}"),
        span: a.span,
    })
}

impl Lowerer<'_> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn handler(
        &mut self,
        tag: &str,
        event: &str,
        control: Option<&str>,
        a: &Attr,
        scope: &Scope,
        locals: u16,
        handlers: &mut Vec<(EventKind, ActionsId, Vec<Code>)>,
    ) -> Result<(), LowerError> {
        // HTML submits implicitly from a single-line input, never a
        // textarea, whose Enter breaks the line: one behaviour on
        // every host.
        if event == "submit" && tag == "textarea" {
            return err(
                "lower-handler-tag",
                "a `textarea` has no `submit`: its Enter breaks the line, as HTML's does; for Enter to send, take the key's event (`keydown=compose` with `action compose(k: string, e: KeyboardEvent)`) and, when `k == \"Enter\" and not e.shiftKey`, send and call `preventDefault()`",
                a.span,
            );
        }
        if (event == "beforeinput" || event == "selectionchange" && !crate::tags::paragraph(tag))
            && !contract_syntax::edits_text(control)
        {
            return err(
                "lower-attr-tag",
                format!("`{event}` requires a plain text input or textarea"),
                a.span,
            );
        }
        if matches!(a.value, Expr::None(_)) {
            return Ok(());
        }
        if matches!(a.value, Expr::Ternary(..)) {
            return self.conditional_handler(event, control, a, scope, locals, handlers);
        }
        let (name, args): (&str, &[Expr]) = match &a.value {
            Expr::Ident(n, _) => (n, &[]),
            Expr::Call(n, args, _) => (n, args),
            _ => {
                return err(
                    "lower-handler",
                    "a handler is an action name or `action(args)`",
                    a.span,
                )
            }
        };
        let Some(ai) = self.action_names.get(name).copied() else {
            return err(
                "lower-unknown-action",
                format!("`{name}` is not an action of the root"),
                a.span,
            );
        };
        // The view is inlined, so a handler behind a child's `action`
        // prop names the real action here: its arity is checked now,
        // not at dispatch (LLP 1006 §8's circle-back; LLP 1017 P1b).
        let valid = contract_analyze::handler_accepts(
            contract_syntax::typed_event(event, control),
            args.len(),
            &self.types.components[0].actions[ai],
        );
        if !valid {
            let params: Vec<(String, Ty)> = (self.root.actions[ai].params.iter())
                .map(|p| p.name.clone())
                .zip(self.types.components[0].actions[ai].iter().cloned())
                .collect();
            let arg_types: Vec<Option<Ty>> = args
                .iter()
                .map(|a| contract_types::infer(a, scope, &self.types.shapes).ok())
                .collect();
            return err(
                "lower-handler-arity",
                contract_analyze::handler_arity_message(
                    event, control, name, args, &params, &arg_types,
                ),
                a.span,
            );
        }
        // Then optionally its `ReorderEvent` (LLP 1094 D2), which the
        // arity rule holds to its type.
        if event == "reorderdrop"
            && self.types.components[0].actions[ai][args.len()..]
                .get(..2)
                .is_none_or(|p| p != [Ty::String, Ty::Option(Box::new(Ty::String))])
        {
            return err(
                "lower-handler-type",
                "`reorderdrop` supplies string and option<string>, then optionally a `ReorderEvent`",
                a.span,
            );
        }
        if matches!(
            event,
            "pan" | "panrelease" | "heightrelease" | "transformgeometry" | "transformrelease"
        ) && self.types.components[0].actions[ai][args.len()..]
            .iter()
            .any(|ty| *ty != Ty::Number)
        {
            return err(
                "lower-handler-type",
                format!("`{event}` supplies only numeric payload parameters"),
                a.span,
            );
        }
        let mut codes = Vec::new();
        for arg in args {
            codes.push(self.expr_code(arg, scope, locals)?);
        }
        let kind = EventKind::from_name(event).expect("tag table admitted an unknown handler");
        handlers.push((kind, self.actions[ai], codes));
        Ok(())
    }

    /// Lower a conditional handler `cond ? actA(x) : actB(y)` / `cond ? actA : none`
    /// (`LLP 1216.000` D5 §5) into a synthesized branching Plan action whose write allowlist
    /// is the union of its reachable arms.
    fn conditional_handler(
        &mut self,
        event: &str,
        control: Option<&str>,
        a: &Attr,
        scope: &Scope,
        locals: u16,
        handlers: &mut Vec<(EventKind, ActionsId, Vec<Code>)>,
    ) -> Result<(), LowerError> {
        enum PlanTree<'e> {
            None,
            Call {
                ai: usize,
                arg_start: u16,
                arg_len: usize,
            },
            Branch {
                cond_param: u16,
                yes: Box<PlanTree<'e>>,
                no: Box<PlanTree<'e>>,
                _m: std::marker::PhantomData<&'e ()>,
            },
        }
        let mut bound_codes: Vec<Code> = Vec::new();
        let mut param_tys: Vec<TypesId> = Vec::new();
        let mut payload_tys: Vec<Ty> = Vec::new();
        let mut writes: Vec<SlotsId> = Vec::new();
        let bool_ty = self.b.primitive(TypeKind::Bool);

        #[allow(clippy::too_many_arguments)]
        fn collect<'e>(
            l: &mut Lowerer<'_>,
            event: &str,
            control: Option<&str>,
            expr: &'e Expr,
            span: Span,
            scope: &Scope,
            locals: u16,
            bool_ty: TypesId,
            bound_codes: &mut Vec<Code>,
            param_tys: &mut Vec<TypesId>,
            payload_tys: &mut Vec<Ty>,
            writes: &mut Vec<SlotsId>,
        ) -> Result<PlanTree<'e>, LowerError> {
            match expr {
                Expr::None(_) => Ok(PlanTree::None),
                Expr::Ternary(cond, yes, no, _) => {
                    let cond_param = operand(param_tys.len(), cond.span(), |most| {
                        format!("conditional handler exceeds {most} parameters")
                    })?;
                    bound_codes.push(l.expr_code(cond, scope, locals)?);
                    param_tys.push(bool_ty);
                    let yes = collect(
                        l,
                        event,
                        control,
                        yes,
                        span,
                        scope,
                        locals,
                        bool_ty,
                        bound_codes,
                        param_tys,
                        payload_tys,
                        writes,
                    )?;
                    let no = collect(
                        l,
                        event,
                        control,
                        no,
                        span,
                        scope,
                        locals,
                        bool_ty,
                        bound_codes,
                        param_tys,
                        payload_tys,
                        writes,
                    )?;
                    Ok(PlanTree::Branch {
                        cond_param,
                        yes: Box::new(yes),
                        no: Box::new(no),
                        _m: std::marker::PhantomData,
                    })
                }
                Expr::Ident(name, _) | Expr::Call(name, _, _) => {
                    let args: &[Expr] = match expr {
                        Expr::Call(_, args, _) => args,
                        _ => &[],
                    };
                    let Some(ai) = l.action_names.get(name.as_str()).copied() else {
                        return err(
                            "lower-unknown-action",
                            format!("`{name}` is not an action of the root"),
                            span,
                        );
                    };
                    let action_params = l.types.components[0].actions[ai].clone();
                    let valid = contract_analyze::handler_accepts(
                        contract_syntax::typed_event(event, control),
                        args.len(),
                        &action_params,
                    );
                    if !valid {
                        let params: Vec<(String, Ty)> = (l.root.actions[ai].params.iter())
                            .map(|p| p.name.clone())
                            .zip(action_params.iter().cloned())
                            .collect();
                        let arg_types: Vec<Option<Ty>> = args
                            .iter()
                            .map(|arg| contract_types::infer(arg, scope, &l.types.shapes).ok())
                            .collect();
                        return err(
                            "lower-handler-arity",
                            contract_analyze::handler_arity_message(
                                event, control, name, args, &params, &arg_types,
                            ),
                            span,
                        );
                    }
                    let arg_start = operand(param_tys.len(), span, |most| {
                        format!("conditional handler exceeds {most} parameters")
                    })?;
                    for (i, arg) in args.iter().enumerate() {
                        bound_codes.push(l.expr_code(arg, scope, locals)?);
                        let ty = l.ty_id(&action_params[i])?;
                        param_tys.push(ty);
                    }
                    if action_params.len() > args.len() {
                        let extra = &action_params[args.len()..];
                        if extra.len() > payload_tys.len() {
                            *payload_tys = extra.to_vec();
                        }
                    }
                    for eff in l.root.actions[ai].effects() {
                        writes.push(l.slot_named(eff.target));
                    }
                    Ok(PlanTree::Call {
                        ai,
                        arg_start,
                        arg_len: args.len(),
                    })
                }
                _ => err(
                    "lower-handler",
                    "a handler is an action name, `action(args)`, `none`, or `cond ? actA : actB`",
                    span,
                ),
            }
        }

        let tree = collect(
            self,
            event,
            control,
            &a.value,
            a.span,
            scope,
            locals,
            bool_ty,
            &mut bound_codes,
            &mut param_tys,
            &mut payload_tys,
            &mut writes,
        )?;
        let payload_start = param_tys.len() as u32;
        for ty in &payload_tys {
            let tid = self.ty_id(ty)?;
            param_tys.push(tid);
        }
        writes.sort_unstable_by_key(|s| s.0);
        writes.dedup();

        let mut asm = Asm::new();
        let mut synth_locals = 0u16;

        fn emit(
            l: &mut Lowerer<'_>,
            asm: &mut Asm,
            tree: &PlanTree<'_>,
            payload_start: u32,
            locals: &mut u16,
        ) -> Result<(), LowerError> {
            match tree {
                PlanTree::None => Ok(()),
                PlanTree::Call {
                    ai,
                    arg_start,
                    arg_len,
                } => {
                    let action = &l.root.actions[*ai];
                    let action_params = &l.types.components[0].actions[*ai];
                    let mut inner = l.sharing.root_scope.clone();
                    let mut frame = Vec::with_capacity(action.params.len());
                    for (pi, p) in action.params.iter().enumerate() {
                        let slot = if pi < *arg_len {
                            u32::from(*arg_start) + pi as u32
                        } else {
                            payload_start + (pi - *arg_len) as u32
                        };
                        frame.push((p.name.clone(), Ref::Param(slot), action_params[pi].clone()));
                    }
                    inner.push(frame);
                    let body = action.body.clone();
                    l.block(asm, &body, &inner, locals)
                }
                PlanTree::Branch {
                    cond_param,
                    yes,
                    no,
                    ..
                } => {
                    let else_lbl = asm.label();
                    let end_lbl = asm.label();
                    asm.load_param(*cond_param);
                    asm.jump_if_false(else_lbl);
                    emit(l, asm, yes, payload_start, locals)?;
                    asm.jump(end_lbl);
                    asm.place(else_lbl);
                    emit(l, asm, no, payload_start, locals)?;
                    asm.place(end_lbl);
                    Ok(())
                }
            }
        }

        emit(self, &mut asm, &tree, payload_start, &mut synth_locals)?;
        let body_code = self.b.code(asm);
        let synth_name = format!("__cond_handler_{}", self.synth_handlers);
        self.synth_handlers += 1;
        let param_pairs: Vec<(String, TypesId)> = param_tys
            .iter()
            .enumerate()
            .map(|(i, &tid)| (format!("p{i}"), tid))
            .collect();
        let param_refs: Vec<(&str, TypesId)> = param_pairs
            .iter()
            .map(|(n, tid)| (n.as_str(), *tid))
            .collect();
        let action_id = self.b.action(&synth_name, &param_refs, &writes, body_code);
        let kind = EventKind::from_name(event).expect("tag table admitted an unknown handler");
        handlers.push((kind, action_id, bound_codes));
        Ok(())
    }
}
