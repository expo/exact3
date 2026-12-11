//! Query declarations use the generated format and its validating readers.
use exact_plan::{builder::PlanBuilder, Plan, PlanError, QueryParamsRow, StrId};

#[test]
fn query_table_round_trips_in_owned_and_lent_plans() {
    let mut b = PlanBuilder::new(1, 2);
    b.query_param("a");
    b.query_param("z");
    let plan = b.finish().unwrap();
    let bytes = plan.encode();
    for decoded in [
        Plan::decode(&bytes).unwrap(),
        Plan::decode_static(Box::leak(bytes.clone().into_boxed_slice())).unwrap(),
    ] {
        assert_eq!(decoded.query_params, plan.query_params);
        assert_eq!(decoded.encode(), bytes);
    }
    let mut empty = plan.clone();
    empty.query_params.clear();
    assert_eq!(bytes.len() - empty.encode().len(), 12);
}

#[test]
fn empty_query_table_has_no_wire_count_and_a_seeded_count_is_refused() {
    let plan = PlanBuilder::new(1, 2).finish().unwrap();
    let mut bytes = plan.encode();
    assert!(Plan::decode(&bytes).unwrap().query_params.is_empty());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    assert!(matches!(
        Plan::decode(&bytes),
        Err(PlanError::TrailingBytes(4))
    ));
}

#[test]
fn truncated_query_rows_and_invalid_names_are_refused() {
    let mut b = PlanBuilder::new(1, 2);
    b.query_param("q");
    let plan = b.finish().unwrap();
    let mut bytes = plan.encode();
    bytes.pop();
    assert!(Plan::decode(&bytes).is_err());
    let mut plan = plan;
    plan.query_params.push(QueryParamsRow {
        name: StrId(u32::MAX),
    });
    assert!(plan.validate().is_err());
    assert!(Plan::decode(&plan.encode()).is_err());
}

#[test]
fn component_slot_cycles_and_deep_def_chains_fail_closed_without_hang_or_overflow() {
    use exact_plan::{
        asm::Asm, ActionsRange, ArgsRange, ArmsId, ArmsRange, ArmsRow, Code, ComponentDefFramesRow,
        ComponentDefsId, ComponentDefsRow, ComponentSlotsRow, ComponentUseActionsRange,
        ComponentUseFramesRow, ComponentUsesId, ComponentUsesRow, DerivesRange, Opcode, RegionKind,
        RegionsId, RegionsRow, SlotsRange,
    };

    let base_plan = || {
        let mut b = PlanBuilder::new(0, 0);
        let mut asm = Asm::new();
        asm.op(Opcode::Unit, &[]);
        asm.op(Opcode::Return, &[]);
        let unit_code = b.code(asm);
        let _ = b.node(0, None, None, 0, &[], &[], None);
        let mut plan = b.finish().unwrap();
        let name = StrId(plan.strings.len() as u32);
        plan.strings.push("C");
        (plan, unit_code, name)
    };
    let push_rootless = |plan: &mut Plan, unit: Code| -> ArmsId {
        let arm = ArmsId(plan.arms.len() as u32);
        let region = RegionsId(plan.regions.len() as u32);
        plan.arms.push(ArmsRow { region });
        plan.regions.push(RegionsRow {
            kind: RegionKind::Each,
            parent: None,
            arm: None,
            order: 0,
            subject: unit,
            key: unit,
            arms: ArmsRange {
                start: arm.0,
                len: 1,
            },
        });
        arm
    };

    // Case 1: self-cyclic `slot_region_to_use` in `component_uses`.
    {
        let (mut plan, unit, name) = base_plan();
        let def_arm = push_rootless(&mut plan, unit);
        let slot_arm = push_rootless(&mut plan, unit);
        plan.component_defs.push(ComponentDefsRow {
            name,
            arm: def_arm,
            props: DerivesRange { start: 0, len: 0 },
        });
        plan.component_def_frames.push(ComponentDefFramesRow {
            def: ComponentDefsId(0),
            slots: SlotsRange { start: 0, len: 0 },
            action_props: ActionsRange { start: 0, len: 0 },
        });
        plan.component_uses.push(ComponentUsesRow {
            def: ComponentDefsId(0),
            parent: None,
            arm: Some(slot_arm),
            order: 0,
            args: ArgsRange { start: 0, len: 0 },
        });
        plan.component_use_frames.push(ComponentUseFramesRow {
            use_id: ComponentUsesId(0),
            action_args: ComponentUseActionsRange { start: 0, len: 0 },
            slot_arm: Some(slot_arm),
        });
        assert_eq!(
            Plan::decode(&plan.encode()),
            Err(PlanError::BadReference {
                table: "component_uses",
                row: 0,
                field: "arm",
            })
        );
    }

    // Case 2: slot region walk for `component_slots` fails closed on stray or over-deep chains.
    {
        let (mut plan, unit, name) = base_plan();
        let def_arm = push_rootless(&mut plan, unit);
        let slot_arm = push_rootless(&mut plan, unit);
        plan.component_defs.push(ComponentDefsRow {
            name,
            arm: def_arm,
            props: DerivesRange { start: 0, len: 0 },
        });
        plan.component_def_frames.push(ComponentDefFramesRow {
            def: ComponentDefsId(0),
            slots: SlotsRange { start: 0, len: 0 },
            action_props: ActionsRange { start: 0, len: 0 },
        });
        plan.component_uses.push(ComponentUsesRow {
            def: ComponentDefsId(0),
            parent: None,
            arm: None,
            order: 0,
            args: ArgsRange { start: 0, len: 0 },
        });
        plan.component_use_frames.push(ComponentUseFramesRow {
            use_id: ComponentUsesId(0),
            action_args: ComponentUseActionsRange { start: 0, len: 0 },
            slot_arm: Some(slot_arm),
        });
        plan.component_slots.push(ComponentSlotsRow {
            def: ComponentDefsId(0),
            parent: None,
            arm: Some(slot_arm),
            order: 0,
        });
        assert_eq!(
            Plan::decode(&plan.encode()),
            Err(PlanError::BadReference {
                table: "component_slots",
                row: 0,
                field: "def",
            })
        );
    }

    // Case 3: linear chain of 20,000 `component_defs` fails closed without stack overflow.
    {
        let (mut plan, unit, name) = base_plan();
        let chain_len = 20_000usize;
        let mut def_arms = Vec::with_capacity(chain_len);
        for _ in 0..chain_len {
            let arm = push_rootless(&mut plan, unit);
            plan.component_defs.push(ComponentDefsRow {
                name,
                arm,
                props: DerivesRange { start: 0, len: 0 },
            });
            def_arms.push(arm);
        }
        plan.component_def_frames.push(ComponentDefFramesRow {
            def: ComponentDefsId(0),
            slots: SlotsRange { start: 0, len: 0 },
            action_props: ActionsRange { start: 0, len: 0 },
        });
        for i in 0..chain_len - 1 {
            plan.component_uses.push(ComponentUsesRow {
                def: ComponentDefsId((i + 1) as u32),
                parent: None,
                arm: Some(def_arms[i]),
                order: 0,
                args: ArgsRange { start: 0, len: 0 },
            });
        }
        assert!(matches!(
            Plan::decode(&plan.encode()),
            Err(PlanError::BadReference {
                table: "component_defs",
                field: "arm",
                ..
            })
        ));
    }
}

#[test]
fn check_code_refuses_offset_overflow_and_out_of_bounds_ranges() {
    use exact_plan::{asm::Asm, Code, CodeError, Opcode};

    let mut b = PlanBuilder::new(0, 0);
    let mut asm = Asm::new();
    asm.op(Opcode::Unit, &[]);
    asm.op(Opcode::Return, &[]);
    let _ = b.code(asm);
    let plan = b.finish().unwrap();
    let len = plan.code.len() as u32;
    assert_eq!(
        plan.check_code(Code {
            offset: u32::MAX,
            len: 1,
        }),
        Err(CodeError::Truncated { pc: 0 })
    );
    assert_eq!(
        plan.check_code(Code {
            offset: len,
            len: 1,
        }),
        Err(CodeError::Truncated { pc: 0 })
    );
    assert_eq!(
        plan.check_code(Code {
            offset: len + 1,
            len: 0,
        }),
        Err(CodeError::Truncated { pc: 0 })
    );
}
