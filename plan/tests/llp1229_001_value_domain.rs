//! W1 verification suite for `LLP 1229.001` D3 / S1a (shared `#![no_std]` value domain,
//! checked `i53`, IEEE-exact `round` / `FloatToInt`, `-0.0 -> +0.0` canonicalization,
//! strict UTF-16 lone-surrogate refusal, Unicode scalar ordering, branded `CanonicalKey`)
//! and `LLP 1229.003` S3(e) (`collection_v7` live-local rebasing).

use exact_plan::asm::Asm;
use exact_plan::builder::PlanBuilder;
use exact_plan::collection::{
    CollectionPlan, Declaration, Operation, WriteSite, WriteSites, KEY_ASCENDING, ORIGIN,
};
use exact_plan::numeric::{
    canonical_f64, decode_utf16_strict, float_to_int, floor_f64, i53_add, i53_div, i53_mul,
    i53_neg, i53_rem, i53_sub, is_i53, round_half_away_from_zero, scalar_to_utf16, slice_scalars,
    string_scalars, string_utf16_len, string_utf8_bytes, trunc_f64, utf16_to_scalar, I53_MAX,
    I53_MIN,
};
use exact_plan::{
    BindingKind, BindingsRow, CanonicalKey, FieldsId, Opcode, Operand, RegionKind, TypeKind, Value,
};

#[test]
fn s1a_i53_bounds_and_checked_arithmetic() {
    assert!(is_i53(0));
    assert!(is_i53(I53_MAX));
    assert!(is_i53(I53_MIN));
    assert!(!is_i53(I53_MAX + 1));
    assert!(!is_i53(I53_MIN - 1));

    assert_eq!(i53_add(I53_MAX, 1), None, "overflow must trap");
    assert_eq!(i53_sub(I53_MIN, 1), None, "underflow must trap");
    assert_eq!(i53_mul(I53_MAX, 2), None, "mul overflow must trap");
    assert_eq!(i53_neg(I53_MIN), Some(I53_MAX));
    assert_eq!(i53_neg(I53_MAX), Some(I53_MIN));
    assert_eq!(i53_div(7, 0), None, "div by zero must trap");
    assert_eq!(i53_rem(7, 0), None, "rem by zero must trap");
    assert_eq!(i53_div(-7, 2), Some(-3), "truncates toward zero");
    assert_eq!(i53_rem(-7, 2), Some(-1), "sign follows dividend");
    assert_eq!(i53_rem(7, -2), Some(1));
}

#[test]
fn s1a_ieee_exact_round_float_to_int_and_signed_zero_canonicalization() {
    // Critical IEEE-754 boundary cases from LLP 1229.001 D3.2:
    assert_eq!(round_half_away_from_zero(-2.5), -3.0);
    assert_eq!(round_half_away_from_zero(2.5), 3.0);
    assert_eq!(round_half_away_from_zero(0.49999999999999994), 0.0);
    assert_eq!(round_half_away_from_zero(-0.49999999999999994), 0.0);
    assert!(round_half_away_from_zero(-0.49999999999999994).is_sign_positive());
    assert_eq!(
        round_half_away_from_zero(4_503_599_627_370_497.0),
        4_503_599_627_370_497.0
    );
    assert_eq!(
        round_half_away_from_zero(-4_503_599_627_370_497.0),
        -4_503_599_627_370_497.0
    );

    assert_eq!(trunc_f64(-2.9), -2.0);
    assert_eq!(floor_f64(-2.1), -3.0);
    assert_eq!(float_to_int(-2.5, 0), Some(-2)); // trunc
    assert_eq!(float_to_int(-2.5, 1), Some(-3)); // floor
    assert_eq!(float_to_int(-2.5, 2), Some(-3)); // half-away-from-zero
    assert_eq!(float_to_int(0.49999999999999994, 2), Some(0));
    assert_eq!(float_to_int(f64::NAN, 0), None);
    assert_eq!(float_to_int(f64::INFINITY, 2), None);
    assert_eq!(float_to_int((I53_MAX + 1) as f64, 0), None);
    assert_eq!(float_to_int(1.0, 9), None);

    // `-0.0` canonicalizes to `+0.0` on canonical_f64 and Value::Float wire round-trip:
    let c = canonical_f64(-0.0).unwrap();
    assert!(c.is_sign_positive() && c == 0.0);
    assert_eq!(canonical_f64(f64::NAN), None);
    assert_eq!(canonical_f64(f64::INFINITY), None);
    let bytes = Value::Float(-0.0).to_bytes();
    let decoded = Value::from_bytes(&bytes).unwrap();
    match decoded {
        Value::Float(v) => assert!(v.is_sign_positive() && v == 0.0),
        other => panic!("expected canonical Value::Float(+0.0), got {other:?}"),
    }
}

#[test]
fn s1a_strict_utf16_scalar_helpers_and_branded_canonical_keys() {
    // Strict UTF-16 refuses lone surrogates fail-closed:
    let emoji_u16: Vec<u16> = "a😀b".encode_utf16().collect();
    assert_eq!(decode_utf16_strict(&emoji_u16).as_deref(), Ok("a😀b"));
    assert!(
        decode_utf16_strict(&[0xD800]).is_err(),
        "lone high surrogate must be refused"
    );
    assert!(
        decode_utf16_strict(&[0xDC00]).is_err(),
        "lone low surrogate must be refused"
    );
    assert!(
        decode_utf16_strict(&[0xD800, 0x0041]).is_err(),
        "high surrogate followed by ASCII must be refused"
    );

    // Scalar vs UTF-16 vs UTF-8 counts & bridges:
    let s = "a😀b";
    assert_eq!(string_scalars(s), 3);
    assert_eq!(string_utf16_len(s), 4);
    assert_eq!(string_utf8_bytes(s), 6);
    assert_eq!(scalar_to_utf16(s, 0), 0);
    assert_eq!(scalar_to_utf16(s, 1), 1);
    assert_eq!(scalar_to_utf16(s, 2), 3);
    assert_eq!(utf16_to_scalar(s, 0), 0);
    assert_eq!(utf16_to_scalar(s, 1), 1);
    assert_eq!(utf16_to_scalar(s, 2), 1); // mid-surrogate clamps to start of scalar
    assert_eq!(utf16_to_scalar(s, 3), 2);
    assert_eq!(slice_scalars(s, 1, 2), "😀");

    // Unicode scalar order: U+E000 < U+10000 (unlike UTF-16 code-unit order):
    let pua = "\u{E000}";
    let supp = "\u{10000}";
    assert!(pua < supp, "Rust &str ordering is Unicode scalar order");

    // Branded CanonicalKey prevents cross-brand & int/string key collisions:
    let k_note_str = CanonicalKey::from_value_branded(Some("Note"), &Value::str("1")).unwrap();
    let k_note_int = CanonicalKey::from_value_branded(Some("Note"), &Value::Int(1)).unwrap();
    let k_user_str = CanonicalKey::from_value_branded(Some("User"), &Value::str("1")).unwrap();
    assert_ne!(k_note_str, k_note_int);
    assert_ne!(k_note_str, k_user_str);
    assert_ne!(k_note_int, k_user_str);
    assert!(
        CanonicalKey::from_value_branded(Some("Note"), &Value::Float(1.0)).is_err(),
        "float cannot be a canonical key"
    );
}

#[test]
fn s3e_collection_v7_rebases_load_local_and_store_local_past_enclosing_locals() {
    let mut b = PlanBuilder::new(1, 1);
    let string = b.primitive(TypeKind::String);
    let bool_ty = b.primitive(TypeKind::Bool);
    let shape = b.record("Note", &[("id", string), ("title", string)]);
    let draft = b.record("NoteDraft", &[("title", string)]);
    let key = FieldsId(b.plan().types[shape.0 as usize].fields.start);
    let failure = b.record(
        "Failure",
        &[("code", string), ("message", string), ("reason", string)],
    );
    let outcome = b.option(failure);
    let none = b.constant(&Value::Option(None));
    let enabled = b.constant(&Value::Bool(true));
    let disabled = b.constant(&Value::Bool(false));
    let pitch = b.constant(&Value::Number(48.0));
    let pending = b.slot("notes.pending", bool_ty, enabled);
    let current = b.slot("notes.current", bool_ty, disabled);
    let col_failure = b.slot("notes.failure", outcome, none);

    let root = b.node(0, None, None, 0, &[], &[], None);
    let list = b.node(
        4,
        Some(root),
        None,
        0,
        &[
            BindingsRow {
                kind: BindingKind::Prop,
                id: 37, // Virtualized
                expr: enabled,
                written: true,
            },
            BindingsRow {
                kind: BindingKind::Prop,
                id: 79, // Estimated item height
                expr: pitch,
                written: true,
            },
        ],
        &[],
        None,
    );
    let mut empty = Asm::new();
    empty.list(0);
    let empty = b.code(empty);
    let mut item_key = Asm::new();
    item_key.load_item(0).field(0);
    let item_key = b.code(item_key);
    let (region, _) = b.region(RegionKind::Each, Some(list), None, 0, empty, item_key, 1);

    let s_val = b.str("hello");
    // Enclosing action binds 2 live locals (local 0, local 1) BEFORE the legacy 2-byte write marker!
    let mut pre = Asm::new();
    pre.str(s_val)
        .simple(Opcode::BindLocal)
        .str(s_val)
        .simple(Opcode::BindLocal);
    let marker_offset = (pre.finish().len() - 1) as u32;

    let mut act = Asm::new();
    act.str(s_val)
        .simple(Opcode::BindLocal)
        .str(s_val)
        .simple(Opcode::BindLocal)
        .simple(Opcode::Unit)
        .simple(Opcode::Pop)
        .simple(Opcode::DropLocal)
        .simple(Opcode::DropLocal);
    let act_code = b.code(act);
    let action = b.action("addNote", &[], &[], act_code);

    // Argument expression uses its own local 0 (`BindLocal`, `StoreLocal(0)`, `LoadLocal(0)`, `DropLocal`)
    // and builds `Record(draft)`.
    let mut arg = Asm::new();
    arg.str(s_val)
        .simple(Opcode::BindLocal)
        .str(s_val)
        .store_local(0)
        .load_local(0)
        .record(draft)
        .simple(Opcode::DropLocal);
    let arg_code = b.code(arg);

    let mut plan = b.finish().expect("valid plan");
    plan.app_id = "test.collection.rebase".into();

    let decl = Declaration {
        name: "notes".into(),
        shape,
        key,
        authority: ORIGIN,
        order: vec![KEY_ASCENDING],
        region,
        pitch: 48.0,
        pending,
        current,
        failure: col_failure,
        sites: WriteSites::from(vec![WriteSite {
            action,
            statement_offset: marker_offset,
            operation: Operation::Add,
            argument: arg_code,
            result: None,
            pending: None,
        }]),
        entities: vec![String::new(), String::new()],
        served: None,
    };

    let (cp, _) = CollectionPlan::from_plan(plan, decl).expect("valid collection plan");
    let lifted = cp.to_format7_plan().expect("to_format7_plan lifts cleanly");

    // Inspect the lifted action bytecode: inner LoadLocal(0) and StoreLocal(0) MUST be rebased to 2!
    let body = lifted.code(lifted.actions[0].body);
    let mut r = exact_plan::bytes::Reader::new(body);
    let mut saw_store_local = Vec::new();
    let mut saw_load_local = Vec::new();
    while !r.is_empty() {
        let op = Opcode::from_wire(r.u8().unwrap()).unwrap();
        match op {
            Opcode::StoreLocal => saw_store_local.push(r.u16().unwrap()),
            Opcode::LoadLocal => saw_load_local.push(r.u16().unwrap()),
            _ => {
                for operand in op.operands() {
                    match operand {
                        Operand::U8 | Operand::Enum(_) => {
                            let _ = r.u8().unwrap();
                        }
                        Operand::U16 => {
                            let _ = r.u16().unwrap();
                        }
                        Operand::U32 | Operand::Str | Operand::Idx(_) => {
                            let _ = r.u32().unwrap();
                        }
                        Operand::F64 => {
                            let _ = r.f64().unwrap();
                        }
                    }
                }
            }
        }
    }
    assert_eq!(
        saw_store_local,
        vec![2],
        "StoreLocal(0) inside inlined arg must rebase past 2 enclosing live locals"
    );
    assert_eq!(
        saw_load_local,
        vec![2],
        "LoadLocal(0) inside inlined arg must rebase past 2 enclosing live locals"
    );
}
