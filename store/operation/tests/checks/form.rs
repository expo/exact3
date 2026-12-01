use super::*;
use exact_operation::form::{
    Builder, Kind, Limit, Refusal, DIGEST, MAX_FIELDS, MAX_INSTRUCTIONS, MAX_KEY_ARITY,
    MAX_LITERAL_BYTES, MAX_PARAMS, MAX_READS, MAX_SETS, MAX_SLOTS, MAX_STACK,
};
use Instruction::*;

fn type_tag(ty: Type) -> u8 {
    match ty {
        Type::Text => 1,
        Type::Int => 2,
        Type::Bool => 3,
    }
}

// This fixture writer can spell packets that the public writer refuses.
pub(super) fn raw(params: &[Type], codes: u8, code: &[Instruction<'_>]) -> Vec<u8> {
    let mut bytes = b"EXOP".to_vec();
    bytes.extend(DIGEST.to_le_bytes());
    bytes.push(params.len() as u8);
    bytes.extend(params.iter().copied().map(type_tag));
    bytes.push(codes);
    bytes.extend((code.len() as u16).to_le_bytes());
    for &op in code {
        match op {
            Param(index) => bytes.extend([0, index]),
            Field { slot, field, ty } => {
                bytes.extend([1, slot]);
                bytes.extend(field.to_le_bytes());
                bytes.push(type_tag(ty));
            }
            Text(value) => {
                bytes.push(2);
                bytes.extend((value.len() as u16).to_le_bytes());
                bytes.extend(value.as_bytes());
            }
            Int(value) => {
                bytes.push(3);
                bytes.extend(value.to_le_bytes());
            }
            Bool(value) => bytes.extend([4, u8::from(value)]),
            Bytes => bytes.push(5),
            Compare(kind) => {
                let tag = match kind {
                    exact_operation::form::Compare::Eq => 0,
                    exact_operation::form::Compare::Ne => 1,
                    exact_operation::form::Compare::Lt => 2,
                    exact_operation::form::Compare::Le => 3,
                    exact_operation::form::Compare::Gt => 4,
                    exact_operation::form::Compare::Ge => 5,
                };
                bytes.extend([6, tag]);
            }
            And => bytes.push(7),
            Or => bytes.push(8),
            Not => bytes.push(9),
            Key {
                collection,
                arity,
                slot,
                absent,
            } => {
                bytes.push(10);
                bytes.extend(collection.to_le_bytes());
                bytes.extend([arity, slot, absent]);
            }
            Require { code } => bytes.extend([11, code]),
            Set {
                collection,
                slot,
                fields,
            } => {
                bytes.push(12);
                bytes.extend(collection.to_le_bytes());
                bytes.extend([slot, fields.len() as u8]);
                for field in fields.iter() {
                    bytes.extend(field.to_le_bytes());
                }
            }
        }
    }
    bytes
}

fn builder_error(params: &[Type], codes: u8, code: &[Instruction<'_>]) -> Refusal {
    let mut builder = Builder::new(params, codes);
    for &instruction in code {
        if let Err(refusal) = builder.push(instruction) {
            return refusal;
        }
    }
    builder.finish().unwrap_err()
}

fn rejected(params: &[Type], code: &[Instruction<'_>], at: Option<u16>, kind: Kind) {
    let expected = Refusal { at, kind };
    assert_eq!(Form::decode(&raw(params, 1, code)).unwrap_err(), expected);
    assert_eq!(builder_error(params, 1, code), expected);
}

fn limited(code: &[Instruction<'_>], at: u16, what: Limit, found: usize, bound: usize) {
    rejected(&[], code, Some(at), Kind::Limit { what, found, bound });
}

#[test]
fn seeded_other_digest_is_refused() {
    let canonical = build(&[], 0, &[]);
    assert_eq!(canonical, raw(&[], 0, &[]));
    let mut foreign = canonical;
    foreign[4] ^= 0x80;
    assert_eq!(
        Form::decode(&foreign).unwrap_err(),
        Refusal {
            at: None,
            kind: Kind::Digest
        }
    );
    foreign[0] ^= 1;
    assert_eq!(Form::decode(&foreign).unwrap_err().kind, Kind::Magic);
}

#[test]
fn seeded_noncanonical_encoding_is_refused() {
    let code = [Bool(true), Require { code: 0 }];
    let mut bytes = build(&[], 1, &code);
    assert_eq!(bytes, raw(&[], 1, &code));
    bytes.push(0);
    assert_eq!(Form::decode(&bytes).unwrap_err().kind, Kind::TrailingBytes);
    bytes.pop();
    bytes[17] = 2;
    assert_eq!(Form::decode(&bytes).unwrap_err().kind, Kind::Encoding);
    let mut invalid_text = raw(&[], 1, &[Text("a")]);
    invalid_text[19] = 0xff;
    assert_eq!(
        Form::decode(&invalid_text).unwrap_err().kind,
        Kind::Encoding
    );
    let mut invalid_type = raw(&[Type::Text], 0, &[]);
    invalid_type[13] = 0xff;
    assert_eq!(Form::decode(&invalid_type).unwrap_err().kind, Kind::Header);
}

#[test]
fn seeded_param_and_codes_respect_header() {
    rejected(&[Type::Int], &[Param(1)], Some(0), Kind::Param);
    rejected(&[], &[Bool(true), Require { code: 1 }], Some(1), Kind::Code);
    rejected(&[], &[Int(0), key(0, 1, 0, 1)], Some(1), Kind::Code);
}

#[test]
fn seeded_operands_respect_type_and_stack_order() {
    let mismatch = |expected, found| Kind::Operand { expected, found };
    rejected(
        &[],
        &[Int(1), Bytes],
        Some(1),
        mismatch(Type::Text, Type::Int),
    );
    rejected(
        &[],
        &[
            Int(1),
            Bool(false),
            Compare(exact_operation::form::Compare::Eq),
        ],
        Some(2),
        mismatch(Type::Int, Type::Bool),
    );
    rejected(
        &[],
        &[
            Bool(false),
            Int(1),
            Compare(exact_operation::form::Compare::Ne),
        ],
        Some(2),
        mismatch(Type::Bool, Type::Int),
    );
    for compare in [
        exact_operation::form::Compare::Lt,
        exact_operation::form::Compare::Le,
        exact_operation::form::Compare::Gt,
        exact_operation::form::Compare::Ge,
    ] {
        rejected(
            &[],
            &[Text("a"), Text("b"), Compare(compare)],
            Some(2),
            mismatch(Type::Int, Type::Text),
        );
        rejected(
            &[],
            &[Int(1), Text("b"), Compare(compare)],
            Some(2),
            mismatch(Type::Int, Type::Text),
        );
        rejected(
            &[],
            &[Text("a"), Int(1), Compare(compare)],
            Some(2),
            mismatch(Type::Int, Type::Text),
        );
    }
    for op in [And, Or] {
        for operands in [[Int(1), Bool(true)], [Bool(true), Int(1)]] {
            rejected(
                &[],
                &[operands[0], operands[1], op],
                Some(2),
                mismatch(Type::Bool, Type::Int),
            );
        }
    }
    for op in [Not, Require { code: 0 }] {
        rejected(&[], &[Int(1), op], Some(1), mismatch(Type::Bool, Type::Int));
    }
    for op in [
        Bytes,
        Compare(exact_operation::form::Compare::Eq),
        And,
        Or,
        Not,
        Require { code: 0 },
    ] {
        rejected(&[], &[op], Some(0), Kind::StackUnderflow);
    }
    rejected(&[], &[key(0, 1, 0, 0)], Some(0), Kind::StackUnderflow);
    rejected(
        &[],
        &[Int(0), key(0, 1, 0, 0), set(0, &[2])],
        Some(2),
        Kind::StackUnderflow,
    );
}

#[test]
fn seeded_stack_must_end_at_each_statement() {
    rejected(&[], &[Int(0)], Some(0), Kind::StackNotEmpty);
    let tail = [
        Int(0),
        Compare(exact_operation::form::Compare::Eq),
        Require { code: 0 },
    ];
    for (prefix, at) in [
        (&[Int(0), Bool(true), Require { code: 0 }][..], 2),
        (&[Int(0), Int(1), key(0, 1, 0, 0)][..], 2),
        (
            &[Int(0), key(0, 1, 0, 0), Int(0), Int(2), set(0, &[2])][..],
            4,
        ),
    ] {
        let mut code = prefix.to_vec();
        code.extend(tail);
        rejected(&[], &code, Some(at), Kind::StackNotEmpty);
    }
}

#[test]
fn seeded_slots_must_be_bound_and_sets_match_collection() {
    rejected(&[], &[field(0, 9, Type::Int)], Some(0), Kind::UnboundSlot);
    rejected(&[], &[Int(1), set(0, &[2])], Some(1), Kind::UnboundSlot);
    rejected(
        &[],
        &[Int(0), key(1, 1, 0, 0), Int(1), set(0, &[2])],
        Some(3),
        Kind::Collection,
    );
}

#[test]
fn seeded_key_arity_and_set_fields_are_well_formed() {
    rejected(&[], &[key(0, 0, 0, 0)], Some(0), Kind::Arity);
    rejected(
        &[],
        &[Int(0), key(0, 1, 0, 0), set(0, &[])],
        Some(2),
        Kind::EmptySet,
    );
    rejected(
        &[],
        &[Int(0), key(0, 1, 0, 0), Int(1), Int(2), set(0, &[2, 2])],
        Some(4),
        Kind::FieldOrder,
    );
}

#[test]
fn seeded_key_and_field_cannot_follow_a_set() {
    let prefix = [Int(0), key(0, 1, 0, 0), Int(1), set(0, &[2])];
    let mut code = prefix.to_vec();
    code.extend([Int(0), key(0, 1, 1, 0)]);
    rejected(&[], &code, Some(5), Kind::ReadAfterSet);
    let mut code = prefix.to_vec();
    code.extend([field(0, 2, Type::Int), set(0, &[3])]);
    rejected(&[], &code, Some(4), Kind::ReadAfterSet);
}

#[test]
fn seeded_table_limits_report_the_found_count_and_bound() {
    let params = [Type::Int; MAX_PARAMS + 1];
    rejected(
        &params,
        &[],
        None,
        Kind::Limit {
            what: Limit::Params,
            found: params.len(),
            bound: MAX_PARAMS,
        },
    );
    let code: Vec<_> = (0..MAX_INSTRUCTIONS / 2)
        .flat_map(|_| [Bool(true), Require { code: 0 }])
        .chain([Bool(true)])
        .collect();
    assert_eq!(
        builder_error(&[], 1, &code),
        Refusal {
            at: Some(MAX_INSTRUCTIONS as u16),
            kind: Kind::Limit {
                what: Limit::Instructions,
                found: code.len(),
                bound: MAX_INSTRUCTIONS,
            },
        },
    );
    let code = vec![Bool(true); MAX_STACK + 1];
    limited(&code, MAX_STACK as u16, Limit::Stack, code.len(), MAX_STACK);
    let slot = MAX_SLOTS as u8;
    for op in [
        key(0, 1, slot, 0),
        field(slot, 2, Type::Int),
        set(slot, &[2]),
    ] {
        limited(&[Int(0), op], 1, Limit::Slots, MAX_SLOTS + 1, MAX_SLOTS);
    }
    let mut code: Vec<_> = (0..=MAX_READS)
        .flat_map(|slot| [Int(0), key(0, 1, slot as u8, 0)])
        .collect();
    limited(
        &code,
        (code.len() - 1) as u16,
        Limit::Reads,
        MAX_READS + 1,
        MAX_READS,
    );
    code.truncate(2);
    code.extend((0..=MAX_SETS).flat_map(|_| [Int(1), set(0, &[2])]));
    limited(
        &code,
        (code.len() - 1) as u16,
        Limit::Sets,
        MAX_SETS + 1,
        MAX_SETS,
    );
    let fields: Vec<_> = (0..=MAX_FIELDS as u32).collect();
    code.truncate(2);
    code.extend((0..fields.len()).map(|_| Int(1)));
    code.push(set(0, &fields));
    limited(
        &code,
        (code.len() - 1) as u16,
        Limit::Fields,
        fields.len(),
        MAX_FIELDS,
    );
    let text = "a".repeat(MAX_LITERAL_BYTES + 1);
    limited(
        &[Text(&text)],
        0,
        Limit::LiteralBytes,
        text.len(),
        MAX_LITERAL_BYTES,
    );
}

fn runtime_dependency_line(manifest: &str) -> Option<&str> {
    manifest.lines().map(str::trim).find(|line| {
        let compact: String = line
            .split('#')
            .next()
            .unwrap()
            .chars()
            .filter(|ch| !ch.is_whitespace() && *ch != '"' && *ch != '\'')
            .collect();
        compact == "[dependencies]"
            || compact.starts_with("[dependencies.")
            || compact.starts_with("dependencies=")
            || compact.starts_with("dependencies.")
            || (compact.starts_with("[target.")
                && (compact.ends_with(".dependencies]") || compact.contains(".dependencies.")))
    })
}

#[test]
fn runtime_manifest_has_no_dependencies() {
    assert_eq!(
        runtime_dependency_line(include_str!("../../Cargo.toml")),
        None
    );
}

#[test]
fn seeded_manifest_guard_checks_target_dependencies() {
    for entry in [
        "[dependencies]",
        "[ dependencies . foo ]",
        "dependencies.foo = '1'",
        "[target.'cfg(unix)'.dependencies]",
        "[target.'cfg(unix)'.dependencies.foo]",
    ] {
        assert_eq!(runtime_dependency_line(entry), Some(entry));
    }
    for entry in [
        "[build-dependencies]",
        "[target.'cfg(unix)'.dev-dependencies]",
    ] {
        assert_eq!(runtime_dependency_line(entry), None);
    }
}

#[test]
fn seeded_set_fields_must_ascend() {
    rejected(
        &[],
        &[Int(0), key(0, 1, 0, 0), Int(1), Int(2), set(0, &[8, 7])],
        Some(4),
        Kind::FieldOrder,
    );
}

#[test]
fn seeded_key_slots_are_bound_once_in_order() {
    rejected(&[], &[Int(0), key(0, 1, 1, 0)], Some(1), Kind::SlotOrder);
    for slot in [0, 2] {
        rejected(
            &[],
            &[Int(0), key(0, 1, 0, 0), Int(1), key(0, 1, slot, 0)],
            Some(3),
            Kind::SlotOrder,
        );
    }
}

#[test]
fn seeded_header_instruction_limit_has_no_index() {
    let mut bytes = raw(&[], 0, &[]);
    bytes[14..16].copy_from_slice(&97_u16.to_le_bytes());
    assert_eq!(
        Form::decode(&bytes).unwrap_err(),
        Refusal {
            at: None,
            kind: Kind::Limit {
                what: Limit::Instructions,
                found: 97,
                bound: 96
            },
        }
    );
}

#[test]
fn seeded_excess_key_terms_report_count_and_bound() {
    let mut code = vec![Int(0); 5];
    code.push(key(0, 5, 0, 0));
    limited(&code, 5, Limit::KeyArity, 5, MAX_KEY_ARITY);
}
