use super::{compile, reject_display};
use exact_core_plan::StyleColumn;
use exact_plan::{
    asm::Asm, builder::PlanBuilder, ActionsId, DerivesId, Opcode, Plan, SlotsId, Value,
};

fn derive(asm: Asm) -> Plan {
    let plan = compile(
        r#"component App:
  state first = true
  derive shown = !first
  action toggle:
    first = !first
  view:
    view display=(shown ? "flex" : "none")
"#,
    );
    let mut builder = PlanBuilder::from_plan(plan);
    let body = builder.code(asm);
    builder.set_derive_body(DerivesId(0), body);
    builder.finish().unwrap()
}

fn toggle(plan: &Plan, before: bool) {
    exact_core_link::emit(plan).unwrap();
    let mut live = exact_core_link::boot(plan, 1, Default::default(), StyleColumn::Web).unwrap();
    assert_eq!(live.derive(DerivesId(0)), Some(&Value::Bool(before)));
    live.action(ActionsId(0), &[]).unwrap();
    assert_eq!(live.derive(DerivesId(0)), Some(&Value::Bool(!before)));
}

#[test]
fn display_callbacks_need_a_body_even_when_the_list_starts_empty() {
    for op in [Opcode::Filter, Opcode::Map] {
        for empty in [false, true] {
            let mut asm = Asm::new();
            let filled = asm.label();
            let start = asm.label();
            let end = asm.label();
            asm.load_slot(SlotsId(0))
                .jump_if_false(filled)
                .list(0)
                .jump(start)
                .place(filled)
                .bool(true)
                .list(1)
                .place(start)
                .each_item(op, end);
            if !empty {
                asm.load_local(0);
            }
            asm.place(end)
                .call(exact_plan::Stdlib::Length)
                .number(0.)
                .simple(Opcode::Gt);
            let wire = derive(asm);
            if empty {
                reject_display(&wire);
                assert!(exact_core_link::emit(&wire).is_err());
            } else {
                toggle(&wire, false);
            }
        }
    }
}

#[test]
fn display_derive_cannot_jump_past_its_return_without_locals() {
    for op in [Opcode::JumpIfFalse, Opcode::Jump, Opcode::JumpIfNone] {
        let mut asm = Asm::new();
        let alternate = asm.label();
        let end = asm.label();
        asm.load_slot(SlotsId(0));
        if op == Opcode::JumpIfNone {
            asm.simple(Opcode::Some)
                .jump_if_none(alternate)
                .simple(Opcode::Unwrap)
                .jump(end)
                .place(alternate)
                .simple(Opcode::Pop);
        } else {
            asm.jump_if_false(alternate)
                .bool(true)
                .jump(end)
                .place(alternate);
        }
        asm.bool(false).place(end);
        let mut plan = derive(asm);
        toggle(&plan, true);
        let body = plan.derives[0].body;
        let pc = instruction_offset(&plan, body, op);
        plan.code.to_mut()[pc + 1..pc + 5].copy_from_slice(&body.len.to_le_bytes());
        let wire = Plan::decode(&plan.encode()).unwrap();
        reject_display(&wire);
        assert!(exact_core_link::emit(&wire).is_err());
    }
}

fn display_expression(plan: &exact_plan::Plan) -> exact_plan::Code {
    plan.bindings
        .iter()
        .find(|b| {
            b.kind == exact_plan::BindingKind::Style
                && b.id == exact_kernel_style::StyleId::Display as u16
                && plan.code(b.expr)[0] != exact_plan::Opcode::Str as u8
        })
        .unwrap()
        .expr
}

fn instruction_offset(
    plan: &exact_plan::Plan,
    expr: exact_plan::Code,
    op: exact_plan::Opcode,
) -> usize {
    let mut reader = exact_plan::bytes::Reader::new(plan.code(expr));
    loop {
        let pc = reader.position();
        if exact_core_eval::instruction(&mut reader).unwrap().0 == op {
            return expr.offset as usize + pc;
        }
    }
}

#[test]
fn display_length_guard_reads_locals_only_while_bound() {
    let row = include_str!("../../fixtures/display-length-row.contract");
    for (guard, op, index) in [
        ("visible(query)", Opcode::LoadLocal, 1u16),
        ("query.length > 0 && query.length < 3", Opcode::LoadLocal, 1),
        (
            r#"[query].filter((v, i) => v != "" && i == 0).length > 0"#,
            Opcode::LoadLocal,
            2,
        ),
        // The callback's item and index have gone out of scope by the time
        // the second condition reads the enclosing row.
        (
            r#"[query].filter((v, i) => v != "").length > 0 && name.length > 0"#,
            Opcode::LoadItem,
            0,
        ),
    ] {
        let mut plan = compile(&format!(
            "fn visible(q: string) -> bool = q.length > 0\n{}",
            row.replace("name.length > 0", guard)
        ));
        exact_core_link::boot(&plan, 1, Default::default(), StyleColumn::Web).unwrap();
        exact_core_link::emit(&plan).unwrap();
        let pc = instruction_offset(&plan, display_expression(&plan), op);
        plan.code.to_mut()[pc] = Opcode::LoadLocal as u8;
        plan.code.to_mut()[pc + 1..pc + 3].copy_from_slice(&index.to_le_bytes());
        let wire = Plan::decode(&plan.encode()).unwrap();
        reject_display(&wire);
        assert!(exact_core_link::emit(&wire).is_err());
    }
}

#[test]
fn display_length_guard_balances_callback_locals() {
    use exact_core_eval::{Scope, Step, Trap};

    struct Query;
    impl Scope for Query {
        fn slot(&mut self, slot: SlotsId, _: usize) -> Result<Value, Trap> {
            assert_eq!(slot, SlotsId(0));
            Ok(Value::str("a"))
        }
        fn executable(&self, _: u32) -> Option<std::rc::Rc<[Step]>> {
            None
        }
        fn cut(&self, region: Option<u32>) -> Option<u16> {
            region.is_none().then_some(0)
        }
    }

    let row = include_str!("../../fixtures/display-length-row.contract");
    for guard in [
        r#"[query].filter((v, i) => !(v == "")).length > 0"#,
        r#"[query].filter((v, i) => !false).length > 0"#,
        r#"[query].filter((v, i) => (i == 0 ? !(v == "") : false)).length > 0"#,
        r#"[query].filter((v, i) => [v].filter((x, j) => !(x == "") && j == i).length > 0).length > 0"#,
        r#"[query].map((v, i) => !!(v == "")).length > 0"#,
        r#"[query].map((v, i) => [v].map((x, j) => !(x == ""))).length > 0"#,
    ] {
        let (plan, expr) = if guard.contains(".map(") {
            let source = row.replace("  view:", &format!("  derive shown = {guard}\n  view:"));
            let plan = compile(&source.replace("name.length > 0", "shown"));
            let body = plan.derives[0].body;
            (plan, body)
        } else {
            let plan = compile(&row.replace("name.length > 0", guard));
            let expr = display_expression(&plan);
            (plan, expr)
        };
        exact_core_link::boot(&plan, 1, Default::default(), StyleColumn::Web).unwrap();
        exact_core_link::emit(&plan).unwrap();
        // Run the same bytes without admission so either side can expose a mismatch.
        let evaluate = |p: &Plan| {
            let steps = exact_core_eval::lower(p.code(expr)).unwrap();
            exact_core_eval::run(&steps, p, &mut Query)
        };
        evaluate(&plan).unwrap();
        let pc = instruction_offset(&plan, expr, Opcode::Not);
        for op in [Opcode::DropLocal, Opcode::BindLocal] {
            let mut changed = plan.clone();
            changed.code.to_mut()[pc] = op as u8;
            if op == Opcode::DropLocal && changed.code[pc + 1] == Opcode::Not as u8 {
                // Restoring the depth cannot make dropping the index legal.
                changed.code.to_mut()[pc + 1] = Opcode::BindLocal as u8;
            }
            let wire = Plan::decode(&changed.encode()).unwrap();
            let error = evaluate(&wire).unwrap_err();
            assert!(
                matches!(error, Trap::Malformed { .. } | Trap::StackUnderflow { .. }),
                "{op:?} in {guard} produced {error:?}"
            );
            reject_display(&wire);
            assert!(exact_core_link::emit(&wire).is_err());
        }
    }
}

#[test]
fn display_length_guard_requires_callbacks_to_finish_even_without_parameter_reads() {
    for (method, op) in [("map", Opcode::Map), ("filter", Opcode::Filter)] {
        let mut plan = compile(&format!(
            r#"component App:
  state query = "a"
  derive shown = [query].{method}((v, i) => !false).length > 0
  view:
    view display=(shown ? "flex" : "none")
"#,
        ));
        exact_core_link::boot(&plan, 1, Default::default(), StyleColumn::Web).unwrap();
        exact_core_link::emit(&plan).unwrap();
        let body = plan.derives[0].body;
        let callback = instruction_offset(&plan, body, op);
        let pc = instruction_offset(&plan, body, Opcode::Not);
        plan.code.to_mut()[pc] = Opcode::Return as u8;
        let wire = Plan::decode(&plan.encode()).unwrap();
        reject_display(&wire);
        assert!(exact_core_link::emit(&wire).is_err());

        // Both an empty list and a completed iteration skip the final return.
        let end = (pc + 6) as u32 - body.offset;
        assert!(end <= body.len);
        plan.derives[0].body.len = end;
        let code = plan.code.to_mut();
        code[callback + 1..callback + 5].copy_from_slice(&end.to_le_bytes());
        code[pc] = Opcode::Jump as u8;
        code[pc + 1..pc + 5].copy_from_slice(&end.to_le_bytes());
        code[pc + 5] = Opcode::Return as u8;
        let wire = Plan::decode(&plan.encode()).unwrap();
        reject_display(&wire);
        assert!(exact_core_link::emit(&wire).is_err());
    }
}

#[test]
fn display_does_not_relax_the_order_of_settled_derives() {
    let mut init = Asm::new();
    init.load_derive(DerivesId(0));
    let plan = derive(init);
    let gaps = super::admit(&plan).unwrap().missing;
    assert_eq!(gaps.get("derives.cycle"), Some(&1), "{gaps:?}");
    assert!(exact_core_link::emit(&plan).is_err());
}

#[test]
fn display_depends_only_on_the_initializers_it_reads() {
    for (input, local) in [
        ("shown", false),
        ("first.length > 0", true),
        ("second.length > 0", true),
    ] {
        let mut plan = compile(&format!(
            r#"component App:
  state query = "shown"
  state first = "a"
  state second = "b"
  derive shown = query.length > 0
  view:
    column:
      view display=(shown ? "flex" : "none")
      if !shown:
        text second display=({input} ? "flex" : "none")
        text first
"#
        ));
        assert_eq!(plan.slots.len(), 3);
        let owner = plan.regions[0].arms.iter().next().unwrap();
        plan.slots[1].owner = Some(owner);
        plan.slots[2].owner = Some(owner);
        let wire = Plan::decode(&plan.encode()).unwrap();
        exact_core_link::emit(&wire).unwrap();

        // The first initializer cannot read a later slot or an item in an if arm.
        // In either case the second initializer never runs.
        let mut forward = Asm::new();
        forward.load_slot(SlotsId(2));
        let mut missing = Asm::new();
        missing.load_item(0);
        for init in [forward, missing] {
            let mut builder = PlanBuilder::from_plan(wire.clone());
            let body = builder.code(init);
            builder.set_slot_init(SlotsId(1), body);
            let wire = builder.finish().unwrap();
            if local {
                reject_display(&wire);
                assert!(exact_core_link::emit(&wire).is_err());
            } else {
                exact_core_link::emit(&wire).unwrap();
                let live =
                    exact_core_link::boot(&wire, 1, Default::default(), StyleColumn::Web).unwrap();
                assert_eq!(live.derive(DerivesId(0)), Some(&Value::Bool(true)));
            }
        }
    }
}
