//! W1 Mode-1 `core-link` display-string relocation parity & kernel `PropId` lockstep tests
//! (`LLP 1229.003` D1.1 / D2.4).

use exact_core_link::emit_terminal;
use exact_kernel::{PropId, StyleId};
use exact_plan::asm::Asm;
use exact_plan::digests::mode1_sha256;
use exact_plan::{
    ActionsRow, BindingKind, BindingsRange, BindingsRow, Code, DeriveKind, DerivesRow, FieldsRange,
    HandlersRange, NodesRow, Opcode, ParamsRange, Plan, StrId, TypeKind, TypesId, TypesRow,
    ViewKind, ViewRow, WritesRange, CORE_PROP_COUNT, CORE_STYLE_COUNT,
    KERNEL_PROP_ACCESSIBILITY_HINT, KERNEL_PROP_ACCESSIBILITY_LABEL,
    KERNEL_PROP_ACCESSIBILITY_VALUE_TEXT, KERNEL_PROP_ID, KERNEL_PROP_PLACEHOLDER,
    KERNEL_PROP_TEXT, KERNEL_PROP_TITLE,
};

#[test]
fn plan_kernel_prop_and_style_constants_match_exact_kernel_in_lockstep() {
    assert_eq!(KERNEL_PROP_TEXT, PropId::Text as u16);
    assert_eq!(KERNEL_PROP_PLACEHOLDER, PropId::Placeholder as u16);
    assert_eq!(
        KERNEL_PROP_ACCESSIBILITY_LABEL,
        PropId::AccessibilityLabel as u16
    );
    assert_eq!(
        KERNEL_PROP_ACCESSIBILITY_HINT,
        PropId::AccessibilityHint as u16
    );
    assert_eq!(
        KERNEL_PROP_ACCESSIBILITY_VALUE_TEXT,
        PropId::AccessibilityValueText as u16
    );
    assert_eq!(KERNEL_PROP_TITLE, PropId::Title as u16);
    assert_eq!(KERNEL_PROP_ID, PropId::Id as u16);

    assert!(
        (PropId::Fetchpriority as u16) < CORE_PROP_COUNT,
        "every core PropId must sit below CORE_PROP_COUNT"
    );
    assert!(
        (StyleId::ContainIntrinsicHeight as u16) < CORE_STYLE_COUNT,
        "every core StyleId must sit below CORE_STYLE_COUNT"
    );
}

fn intern(p: &mut Plan, s: &str) -> StrId {
    if let Some(pos) = p.strings.iter().position(|x| x == s) {
        return StrId(pos as u32);
    }
    let id = StrId(p.strings.len() as u32);
    p.strings.push(s.to_owned());
    id
}

fn push_code(p: &mut Plan, asm: Asm) -> Code {
    let bytes = asm.finish();
    let offset = p.code.len() as u32;
    p.code.to_mut().extend_from_slice(&bytes);
    Code {
        offset,
        len: bytes.len() as u32,
    }
}

fn build_copy_plan(labels: [&str; 3], url: &str, role_cmp: &str) -> Plan {
    let mut p = Plan::default();
    p.kernel_schema_digest = exact_kernel::SCHEMA_DIGEST;
    p.seed_generic_stacks();
    let num_ty = TypesId(p.types.len() as u32);
    let n_name = intern(&mut p, "number");
    p.types.push(TypesRow {
        kind: TypeKind::Number,
        name: n_name,
        elem: None,
        fields: FieldsRange::default(),
    });
    let open_url = intern(&mut p, "openURL");
    let url_s = intern(&mut p, url);
    let admin = intern(&mut p, "admin");
    let rhs = intern(&mut p, role_cmp);

    let mut d = Asm::new();
    let j1 = d.label();
    let j2 = d.label();
    d.str(admin);
    d.str(rhs);
    d.simple(Opcode::Eq);
    d.jump_if_false(j1);
    d.number(1.0);
    d.jump(j2);
    d.place(j1);
    d.number(0.0);
    d.place(j2);
    let d_code = push_code(&mut p, d);
    let d_name = intern(&mut p, "isAdmin");
    p.derives.push(DerivesRow {
        name: d_name,
        ty: num_ty,
        body: d_code,
        owner: None,
        unsettled: false,
        kind: DeriveKind::Ordinary,
    });

    let mut a = Asm::new();
    a.str(url_s);
    a.command(open_url, 1);
    let a_code = push_code(&mut p, a);
    let a_name = intern(&mut p, "go");
    p.actions.push(ActionsRow {
        name: a_name,
        params: ParamsRange::default(),
        writes: WritesRange::default(),
        body: a_code,
    });

    let l0 = intern(&mut p, labels[0]);
    let l1 = intern(&mut p, labels[1]);
    let l2 = intern(&mut p, labels[2]);
    let mut b = Asm::new();
    let jf1 = b.label();
    let je1 = b.label();
    let jf2 = b.label();
    let je2 = b.label();
    b.bool(true);
    b.jump_if_false(jf1);
    b.str(l0);
    b.jump(je1);
    b.place(jf1);
    b.bool(false);
    b.jump_if_false(jf2);
    b.str(l1);
    b.jump(je2);
    b.place(jf2);
    b.str(l2);
    b.place(je2);
    b.place(je1);
    let b_code = push_code(&mut p, b);
    p.bindings.to_mut().push(BindingsRow {
        kind: BindingKind::Prop,
        id: PropId::Text as u16,
        expr: b_code,
        written: true,
    });
    p.nodes.to_mut().push(NodesRow {
        node_type: 1,
        bindings: BindingsRange { start: 0, len: 1 },
        handlers: HandlersRange::default(),
        surface: None,
    });
    p.view.to_mut().push(ViewRow {
        kind: ViewKind::Node,
        payload: 0,
        subtree_end: 1,
    });
    p
}

fn extract_body_matcher(emitted: &str) -> &str {
    let start = emitted
        .find("body: |wire| match wire {")
        .expect("body matcher");
    let rest = &emitted[start..];
    let end = rest.find("\n    },").expect("end of body matcher");
    &rest[..end + 7]
}

#[test]
fn mode1_display_relocation_matches_core_link_across_splits_and_merges() {
    let base = build_copy_plan(["Buy", "Sold Out", "Buy"], "https://ok.example", "admin");
    let split = build_copy_plan(
        ["Take it", "Sold Out", "Buy"],
        "https://ok.example",
        "admin",
    );
    let pre_merge = build_copy_plan(["Buy", "Sell", "Next"], "https://ok.example", "admin");
    let merged = build_copy_plan(["Buy", "Buy", "Next"], "https://ok.example", "admin");

    let base_emit = emit_terminal(&base).expect("emit base");
    let split_emit = emit_terminal(&split).expect("emit split");
    let pre_merge_emit = emit_terminal(&pre_merge).expect("emit pre_merge");
    let merged_emit = emit_terminal(&merged).expect("emit merged");

    let base_body = extract_body_matcher(&base_emit);
    let split_body = extract_body_matcher(&split_emit);
    let pre_merge_body = extract_body_matcher(&pre_merge_emit);
    let merged_body = extract_body_matcher(&merged_emit);

    // 1. Both `mode1_sha256` AND `core-link` emitted `body:` matcher stay IDENTICAL
    //    across display-copy split AND merge!
    assert_eq!(
        mode1_sha256(&base, 0).unwrap(),
        mode1_sha256(&split, 0).unwrap()
    );
    assert_eq!(
        base_body, split_body,
        "core-link Links.body must dispatch unchanged across display-copy split"
    );
    assert_eq!(
        mode1_sha256(&pre_merge, 0).unwrap(),
        mode1_sha256(&merged, 0).unwrap()
    );
    assert_eq!(
        pre_merge_body, merged_body,
        "core-link Links.body must dispatch unchanged across display-copy merge"
    );
    // Display binding relocates all 3 display string slots (`d0_0`, `d1_0`, `d2_0`).
    assert!(base_body.contains("d0_0") && base_body.contains("d1_0") && base_body.contains("d2_0"));
    // Non-display openURL action and Eq derive are pinned literally (exact byte slices, NOT relocated).
    let open_url_wire = base.code(base.actions[0].body);
    let eq_wire = base.code(base.derives[0].body);
    assert!(
        base_body.contains(&format!("{open_url_wire:?} =>")),
        "openURL body must stay pinned as an exact match arm"
    );
    assert!(
        base_body.contains(&format!("{eq_wire:?} =>")),
        "Eq comparison body must stay pinned as an exact match arm"
    );

    // 2. Non-display authority edits (openURL target or comparison string) MUST diverge in
    //    `mode1_sha256` (refused by Mode-1 admission!).
    let evil_url = build_copy_plan(["Buy", "Sold Out", "Buy"], "https://evil.example", "admin");
    let evil_cmp = build_copy_plan(["Buy", "Sold Out", "Buy"], "https://ok.example", "guest");
    assert_ne!(
        mode1_sha256(&base, 0).unwrap(),
        mode1_sha256(&evil_url, 0).unwrap()
    );
    assert_ne!(
        mode1_sha256(&base, 0).unwrap(),
        mode1_sha256(&evil_cmp, 0).unwrap()
    );
}
