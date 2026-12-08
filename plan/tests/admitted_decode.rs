//! W1 tests for product-specialized admitted-table decoding (`LLP 1228.000` S0 / D3.1).

use exact_plan::{
    asm::Asm, builder::PlanBuilder, table_id, BindingKind, BindingsRow, Code, NodesRow, Plan,
    PlanError, TypeKind,
};

const HELLO_MASK: u128 = (1u128 << table_id::STACKS)
    | (1u128 << table_id::STACK_MEMBERS)
    | (1u128 << table_id::NODES)
    | (1u128 << table_id::BINDINGS);

fn hello_like_plan() -> Plan {
    let mut b = PlanBuilder::new(0, 0);
    let text = b.str("Hello world");
    let mut asm = Asm::new();
    asm.str(text);
    let expr = b.code(asm);
    let _ = b.node(
        1,
        None,
        None,
        0,
        &[BindingsRow {
            kind: BindingKind::Prop,
            id: 0,
            expr,
            written: true,
        }],
        &[],
        None,
    );
    b.finish().expect("hello-like plan validates")
}

#[test]
fn admitted_decoder_round_trips_matching_plan_and_refuses_unadmitted_tables() {
    let hello = hello_like_plan();
    assert_eq!(hello.populated_tables_mask(), HELLO_MASK);
    let bytes = hello.encode();
    let decoded = Plan::decode_admitted::<HELLO_MASK>(&bytes).expect("hello decodes");
    assert_eq!(decoded, Plan::decode(&bytes).unwrap());

    // Plan with a `slots` table (outside HELLO_MASK) must fail with UnsupportedTable.
    let mut b = PlanBuilder::new(0, 0);
    let num = b.primitive(TypeKind::Number);
    let mut init = Asm::new();
    init.number(1.0);
    let init = b.code(init);
    let _ = b.slot("count", num, init);
    let stateful_bytes = b.finish().unwrap().encode();
    let err = Plan::decode_admitted::<HELLO_MASK>(&stateful_bytes).unwrap_err();
    assert!(
        matches!(err, PlanError::UnsupportedTable { .. }),
        "expected UnsupportedTable, got {err:?}"
    );
}

#[test]
fn admitted_decoder_enforces_field_validation_inside_admitted_tables() {
    // Seed an out-of-range binding index on a node inside HELLO_MASK: must fail BadReference!
    let mut plan = hello_like_plan();
    plan.nodes.to_mut()[0].bindings.len = 99;
    let bad_bytes = plan.encode();
    let err = Plan::decode_admitted::<HELLO_MASK>(&bad_bytes).unwrap_err();
    assert!(
        matches!(
            err,
            PlanError::BadReference {
                table: "nodes",
                row: 0,
                field: "bindings"
            }
        ),
        "expected BadReference on nodes.bindings, got {err:?}"
    );

    // Seed an out-of-range `Code` slice on a binding inside HELLO_MASK: must fail BadReference!
    let mut bad_code = hello_like_plan();
    bad_code.bindings.to_mut()[0] = BindingsRow {
        kind: BindingKind::Prop,
        id: 0,
        expr: Code {
            offset: 9999,
            len: 4,
        },
        written: true,
    };
    let err = Plan::decode_admitted::<HELLO_MASK>(&bad_code.encode()).unwrap_err();
    assert!(
        matches!(
            err,
            PlanError::BadReference {
                table: "bindings",
                row: 0,
                field: "expr"
            }
        ),
        "expected BadReference on bindings.expr, got {err:?}"
    );

    // Seed a parent node cycle inside HELLO_MASK: `validate_site_depth` must still catch it!
    let mut cyclic = hello_like_plan();
    cyclic.nodes.to_mut().push(NodesRow {
        node_type: 1,
        parent: Some(exact_plan::NodesId(1)),
        arm: None,
        order: 1,
        bindings: Default::default(),
        handlers: Default::default(),
        surface: None,
    });
    let err = Plan::decode_admitted::<HELLO_MASK>(&cyclic.encode()).unwrap_err();
    assert!(
        matches!(
            err,
            PlanError::SiteTooDeep {
                table: "nodes",
                row: 1
            }
        ),
        "expected SiteTooDeep on self-parented node, got {err:?}"
    );
}
