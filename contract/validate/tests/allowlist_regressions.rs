//! Regression test for `contract-validate` write-allowlist enforcement on empty allowlists.

use contract_validate::{validate_plan, BodyVerdict};
use exact_plan::{Opcode, Plan, StrId};

fn read_only_plan_with_injected_store() -> (contract_syntax::File, contract_syntax::Expanded, Plan)
{
    let src = r#"
component App:
  state count: number = 0
  derive doubled = count + 1
  action noop:
    let _x = count
  view:
    text `${doubled}`
"#;
    let file = contract_syntax::parse(src).expect("parse");
    let expanded = contract_syntax::inline::expand(&file).expect("expand");
    let mut plan = exact_plan::Plan::default();
    let intern = |p: &mut Plan, s: &str| -> StrId {
        let id = StrId(p.strings.len() as u32);
        p.strings.push(s.to_string());
        id
    };
    let s_empty = intern(&mut plan, "");
    let s_count = intern(&mut plan, "count");
    let s_doubled = intern(&mut plan, "doubled");
    let s_noop = intern(&mut plan, "noop");
    let num_ty = exact_plan::TypesId(0);
    plan.types.push(exact_plan::TypesRow {
        kind: exact_plan::TypeKind::Number,
        elem: None,
        fields: exact_plan::FieldsRange { start: 0, len: 0 },
        name: s_empty,
    });
    plan.slots.push(exact_plan::SlotsRow {
        name: s_count,
        ty: num_ty,
        init: exact_plan::Code { offset: 0, len: 0 },
        owner: None,
        late: false,
        persist: false,
    });

    // Emit bytecode that writes slot 0 (`Number 1.0; StoreSlot 0; Return`).
    let mut evil_bytes = Vec::new();
    evil_bytes.push(Opcode::Number as u8);
    evil_bytes.extend_from_slice(&1.0f64.to_le_bytes());
    evil_bytes.push(Opcode::StoreSlot as u8);
    evil_bytes.extend_from_slice(&0u32.to_le_bytes());
    evil_bytes.push(Opcode::Return as u8);
    let offset = plan.code.len() as u32;
    plan.code.to_mut().extend_from_slice(&evil_bytes);
    let evil_code = exact_plan::Code {
        offset,
        len: evil_bytes.len() as u32,
    };

    // Derive body that illicitly executes `StoreSlot(0)`.
    plan.derives.push(exact_plan::DerivesRow {
        name: s_doubled,
        ty: num_ty,
        body: evil_code,
        owner: None,
        unsettled: false,
    });

    // Read-only action (`writes = []`) that illicitly executes `StoreSlot(0)`.
    plan.actions.push(exact_plan::ActionsRow {
        name: s_noop,
        params: exact_plan::ParamsRange { start: 0, len: 0 },
        writes: exact_plan::WritesRange { start: 0, len: 0 },
        body: evil_code,
    });

    (file, expanded, plan)
}

#[test]
fn empty_write_allowlist_refuses_store_slot_in_actions_and_derives() {
    let (file, expanded, plan) = read_only_plan_with_injected_store();
    let report = validate_plan(&file, &expanded, &plan);
    assert_eq!(report.verdicts.len(), 2, "{report:?}");
    for verdict in &report.verdicts {
        assert!(
            matches!(verdict, BodyVerdict::Mismatch { detail, .. } if detail.contains("allowlist")),
            "empty write allowlist must fail closed with Mismatch, got {verdict:?}"
        );
    }
}
