use super::*;
use exact_operation::{
    authorize_and_evaluate, dry_run, dry_run_authorized, probe_affordances, verify_receipt,
    Affordance, Candidate, CommitReceipt, DelegationDenial, DelegationPolicy, EffectCeiling,
    EffectClass, ProbeEntry, ReceiptCheck,
};
use std::collections::BTreeMap;

#[derive(Clone)]
struct MemStore {
    rows: BTreeMap<(u16, i64), BTreeMap<u32, OwnedValue>>,
    handle_bias: u32,
    key_calls: std::cell::Cell<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum OwnedValue {
    Text(String),
    Int(i64),
}

impl OwnedValue {
    fn as_ref(&self) -> Value<'_> {
        match self {
            Self::Text(s) => Value::Text(s.as_str()),
            Self::Int(n) => Value::Int(*n),
        }
    }
}

impl MemStore {
    fn new() -> Self {
        Self {
            rows: BTreeMap::new(),
            handle_bias: 100,
            key_calls: std::cell::Cell::new(0),
        }
    }

    fn insert(
        &mut self,
        collection: u16,
        id: i64,
        fields: impl IntoIterator<Item = (u32, OwnedValue)>,
    ) {
        self.rows
            .insert((collection, id), fields.into_iter().collect());
    }

    fn set_field(&mut self, collection: u16, id: i64, field: u32, value: OwnedValue) {
        self.rows
            .get_mut(&(collection, id))
            .expect("row exists")
            .insert(field, value);
    }

    fn remove(&mut self, collection: u16, id: i64) {
        self.rows.remove(&(collection, id));
    }

    fn row_by_handle(&self, handle: u32) -> Option<&BTreeMap<u32, OwnedValue>> {
        let idx = handle.checked_sub(self.handle_bias)? as usize;
        self.rows.values().nth(idx)
    }
}

impl<'a> Reads<'a> for &'a MemStore {
    type Row = u32;
    type Error = Infallible;

    fn key(
        &self,
        collection: u16,
        key: &[Value<'a>],
    ) -> Result<Held<Option<Self::Row>>, Self::Error> {
        self.key_calls.set(self.key_calls.get() + 1);
        let [Value::Int(id)] = key else {
            return Ok(Held::Yes(None));
        };
        if *id < 0 {
            return Ok(Held::NotHeld);
        }
        let pos = self.rows.keys().position(|k| *k == (collection, *id));
        Ok(Held::Yes(pos.map(|idx| self.handle_bias + idx as u32)))
    }

    fn field(&self, row: Self::Row, field: u32) -> Option<Value<'a>> {
        self.row_by_handle(row)?.get(&field).map(OwnedValue::as_ref)
    }
}

/// Rename note in collection 0: key(param 0), require field 1 == "open" (code 1), set field 0 = param 1.
fn rename_note_form() -> Vec<u8> {
    use exact_operation::form::Compare as Cmp;
    use Instruction::*;
    build(
        &[Type::Int, Type::Text],
        3,
        &[
            Param(0),
            key(0, 1, 0, 0),
            field(0, 1, Type::Text),
            Text("open"),
            Compare(Cmp::Eq),
            Require { code: 1 },
            Param(1),
            Instruction::Set {
                collection: 0,
                slot: 0,
                fields: Fields::new(&[0]),
            },
        ],
    )
}

/// Read-only check in collection 0: key(param 0), require field 1 == "open" (code 1).
fn check_open_form() -> Vec<u8> {
    use exact_operation::form::Compare as Cmp;
    use Instruction::*;
    build(
        &[Type::Int],
        2,
        &[
            Param(0),
            key(0, 1, 0, 0),
            field(0, 1, Type::Text),
            Text("open"),
            Compare(Cmp::Eq),
            Require { code: 1 },
        ],
    )
}

/// Multi-collection write touching collection 2 and collection 1 (deduplicated ascending check).
fn two_collection_form() -> Vec<u8> {
    use Instruction::*;
    build(
        &[Type::Int, Type::Int],
        2,
        &[
            Param(0),
            key(2, 1, 0, 0),
            Param(1),
            key(1, 1, 1, 1),
            Int(10),
            Int(20),
            Instruction::Set {
                collection: 2,
                slot: 0,
                fields: Fields::new(&[0, 1]),
            },
            Int(30),
            Instruction::Set {
                collection: 1,
                slot: 1,
                fields: Fields::new(&[0]),
            },
        ],
    )
}

#[test]
fn seeded_footprint_classifies_reads_writes_and_digest() {
    let read_bytes = check_open_form();
    let write_bytes = rename_note_form();
    let multi_bytes = two_collection_form();

    let (read_fp, write_fp, multi_fp) = without_alloc(|| {
        let r = Form::decode(&read_bytes).unwrap();
        let w = Form::decode(&write_bytes).unwrap();
        let m = Form::decode(&multi_bytes).unwrap();
        (r.footprint(), w.footprint(), m.footprint())
    });

    assert_eq!(read_fp.effect, EffectClass::ReadOnly);
    assert_eq!(read_fp.read_collections(), &[0]);
    assert!(read_fp.write_collections().is_empty());
    assert_eq!(read_fp.key_reads, 1);
    assert_eq!(read_fp.set_count, 0);

    assert_eq!(write_fp.effect, EffectClass::Mutating);
    assert_eq!(write_fp.read_collections(), &[0]);
    assert_eq!(write_fp.write_collections(), &[0]);
    assert_eq!(write_fp.total_set_fields, 1);

    assert_eq!(multi_fp.effect, EffectClass::Mutating);
    assert_eq!(multi_fp.read_collections(), &[1, 2]);
    assert_eq!(multi_fp.write_collections(), &[1, 2]);
    assert_eq!(multi_fp.set_count, 2);
    assert_eq!(multi_fp.total_set_fields, 3);

    // Mutating any literal byte of a valid form changes its form_digest.
    let mut alt_bytes = rename_note_form();
    let pos = alt_bytes.windows(4).position(|w| w == b"open").unwrap();
    alt_bytes[pos] = b'O';
    let alt_fp = Form::decode(&alt_bytes).unwrap().footprint();
    assert_ne!(write_fp.form_digest, alt_fp.form_digest);

    // Evaluation stack size remains unchanged (3,616 B on 64-bit targets).
    #[cfg(target_pointer_width = "64")]
    assert_eq!(std::mem::size_of::<Evaluation<'_, u32>>(), 3616);
}

#[test]
fn seeded_receipt_detects_toctou_drift_without_allocating() {
    let bytes = rename_note_form();
    let form = Form::decode(&bytes).unwrap();

    let mut store = MemStore::new();
    store.insert(
        0,
        1,
        [
            (0, OwnedValue::Text("Old".into())),
            (1, OwnedValue::Text("open".into())),
        ],
    );
    let args = [Value::Int(1), Value::Text("New")];
    let mut eval = Evaluation::new();

    let preview = without_alloc(|| dry_run(&form, &args, &&store, &mut eval).unwrap());
    assert_eq!(preview.verdict, Verdict::Changed);
    assert_eq!(preview.effect, EffectClass::Mutating);
    assert_eq!(preview.changed_rows, 1);
    assert_eq!(preview.changed_fields, 1);

    // Before -> after diff reads directly from snapshot without growing Evaluation.
    let store_ref = &store;
    let change = eval.changes().next().unwrap();
    let diffs: Vec<_> = change.diffs(&store_ref).collect();
    assert_eq!(
        diffs,
        vec![(0, Some(Value::Text("Old")), Value::Text("New"))]
    );

    // Hex round-trip rejects invalid lengths and non-hex characters.
    let hex = preview.receipt.to_hex();
    let hex_str = core::str::from_utf8(&hex).unwrap();
    assert_eq!(CommitReceipt::from_hex(hex_str), Some(preview.receipt));
    assert_eq!(CommitReceipt::from_hex(&hex_str[..63]), None);
    let mut bad_hex = hex_str.to_string();
    bad_hex.replace_range(0..1, "z");
    assert_eq!(CommitReceipt::from_hex(&bad_hex), None);

    // Different snapshot-local row handle bias still validates identically.
    let mut reloaded = store.clone();
    reloaded.handle_bias = 9000;
    let check = without_alloc(|| {
        verify_receipt(&form, &args, &&reloaded, preview.receipt, &mut eval).unwrap()
    });
    assert_eq!(check, ReceiptCheck::Valid(preview));
    assert_eq!(eval.changes().count(), 1);

    // Seed 1: prior value of Set field drifts ("Old" -> "Other") -> Drifted & changes cleared!
    let mut drifted_title = store.clone();
    drifted_title.set_field(0, 1, 0, OwnedValue::Text("Other".into()));
    let check = without_alloc(|| {
        verify_receipt(&form, &args, &&drifted_title, preview.receipt, &mut eval).unwrap()
    });
    assert_eq!(
        check,
        ReceiptCheck::Drifted {
            actual_verdict: Verdict::Changed,
            actual_changed_rows: 1,
            actual_changed_fields: 1,
        }
    );
    assert_eq!(eval.changes().count(), 0);
    assert_eq!(eval.reads().count(), 1);

    // Seed 2: guard field drifts ("open" -> "closed") -> Drifted with Refused(1).
    let mut drifted_status = store.clone();
    drifted_status.set_field(0, 1, 1, OwnedValue::Text("closed".into()));
    let check = without_alloc(|| {
        verify_receipt(&form, &args, &&drifted_status, preview.receipt, &mut eval).unwrap()
    });
    assert_eq!(
        check,
        ReceiptCheck::Drifted {
            actual_verdict: Verdict::Refused(1),
            actual_changed_rows: 0,
            actual_changed_fields: 0,
        }
    );
    assert_eq!(eval.changes().count(), 0);

    // Seed 3: row disappears -> Drifted with Refused(0).
    let mut missing = store.clone();
    missing.remove(0, 1);
    let check = without_alloc(|| {
        verify_receipt(&form, &args, &&missing, preview.receipt, &mut eval).unwrap()
    });
    assert_eq!(
        check,
        ReceiptCheck::Drifted {
            actual_verdict: Verdict::Refused(0),
            actual_changed_rows: 0,
            actual_changed_fields: 0,
        }
    );

    // Seed 4: dense form performing 68 field reads (4 Field + 8 Sets x 8 fields) hashes cleanly
    // with streaming Sha256 and zero allocations.
    let fields_8 = [0, 1, 2, 3, 4, 5, 6, 7];
    let mut dense_code = vec![Instruction::Param(0), key(0, 1, 0, 0)];
    for i in 0..4 {
        dense_code.push(field(0, i as u32, Type::Int));
        dense_code.push(Instruction::Int(i as i64));
        dense_code.push(Instruction::Compare(Compare::Eq));
        dense_code.push(Instruction::Require { code: 0 });
    }
    for s in 0..8 {
        for f in 0..8 {
            dense_code.push(Instruction::Int(10 + s as i64 + f as i64));
        }
        dense_code.push(Instruction::Set {
            collection: 0,
            slot: 0,
            fields: Fields::new(&fields_8),
        });
    }
    let dense_bytes = build(&[Type::Int], 1, &dense_code);
    let dense_form = Form::decode(&dense_bytes).unwrap();
    let mut dense_store = MemStore::new();
    dense_store.insert(0, 7, (0..8).map(|f| (f, OwnedValue::Int(f as i64))));
    let dense_args = [Value::Int(7)];
    let dense_preview =
        without_alloc(|| dry_run(&dense_form, &dense_args, &&dense_store, &mut eval).unwrap());
    assert_eq!(dense_preview.verdict, Verdict::Changed);
    assert_eq!(dense_preview.changed_fields, 8);
}

#[test]
fn seeded_affordance_probe_separates_ready_and_refused() {
    let rename_bytes = rename_note_form();
    let check_bytes = check_open_form();
    let multi_bytes = two_collection_form();
    let rename_form = Form::decode(&rename_bytes).unwrap();
    let check_form = Form::decode(&check_bytes).unwrap();
    let multi_form = Form::decode(&multi_bytes).unwrap();

    let mut store = MemStore::new();
    store.insert(
        0,
        1,
        [
            (0, OwnedValue::Text("Old".into())),
            (1, OwnedValue::Text("open".into())),
        ],
    );
    store.insert(
        0,
        2,
        [
            (0, OwnedValue::Text("Locked".into())),
            (1, OwnedValue::Text("closed".into())),
        ],
    );

    let a_valid = [Value::Int(1), Value::Text("New")];
    let a_noop = [Value::Int(1), Value::Text("Old")];
    let a_closed = [Value::Int(2), Value::Text("Edit")];
    let a_absent = [Value::Int(99), Value::Text("Ghost")];
    let a_not_held = [Value::Int(-1), Value::Text("Remote")];
    let a_bad = [Value::Text("wrong")];
    let a_read = [Value::Int(1)];
    let a_disallowed = [Value::Int(1), Value::Int(2)];

    let candidates = [
        Candidate {
            id: 10,
            form: &rename_form,
            arguments: &a_valid,
        },
        Candidate {
            id: 11,
            form: &rename_form,
            arguments: &a_noop,
        },
        Candidate {
            id: 12,
            form: &rename_form,
            arguments: &a_closed,
        },
        Candidate {
            id: 13,
            form: &rename_form,
            arguments: &a_absent,
        },
        Candidate {
            id: 14,
            form: &rename_form,
            arguments: &a_not_held,
        },
        Candidate {
            id: 15,
            form: &rename_form,
            arguments: &a_bad,
        },
        Candidate {
            id: 16,
            form: &check_form,
            arguments: &a_read,
        },
        Candidate {
            id: 17,
            form: &multi_form,
            arguments: &a_disallowed,
        },
    ];
    let policy = DelegationPolicy {
        ceiling: EffectCeiling::RequireReceiptForWrites,
        allowed_collections: Some(&[0]),
        max_changed_rows: 4,
        max_changed_fields: 8,
    };

    let mut eval = Evaluation::new();
    let mut results = [ProbeEntry {
        id: 0,
        affordance: Affordance::Fault,
    }; 8];

    // Confirm disallowed collection triggers zero Reads::key calls.
    store.key_calls.set(0);
    let only_disallowed = [candidates[7]];
    let mut single = [results[0]; 1];
    without_alloc(|| {
        probe_affordances(
            &only_disallowed,
            &&store,
            Some(&policy),
            &mut eval,
            &mut single,
        )
        .unwrap()
    });
    assert_eq!(store.key_calls.get(), 0);
    assert_eq!(
        single[0].affordance,
        Affordance::Denied(DelegationDenial::CollectionNotAllowed { collection: 1 })
    );

    let count = without_alloc(|| {
        probe_affordances(&candidates, &&store, Some(&policy), &mut eval, &mut results).unwrap()
    });
    assert_eq!(count, 8);
    assert!(matches!(
        results[0].affordance,
        Affordance::Ready {
            effect: EffectClass::Mutating,
            changes: true,
            changed_rows: 1,
            changed_fields: 1,
            ..
        }
    ));
    assert!(matches!(
        results[1].affordance,
        Affordance::Ready {
            effect: EffectClass::Mutating,
            changes: false,
            changed_rows: 0,
            changed_fields: 0,
            ..
        }
    ));
    assert_eq!(results[2].affordance, Affordance::Refused { code: 1 });
    assert_eq!(results[3].affordance, Affordance::Refused { code: 0 });
    assert_eq!(results[4].affordance, Affordance::NotHeld);
    assert_eq!(results[5].affordance, Affordance::InvalidArguments);
    assert!(matches!(
        results[6].affordance,
        Affordance::Ready {
            effect: EffectClass::ReadOnly,
            changes: false,
            ..
        }
    ));
    assert_eq!(
        results[7].affordance,
        Affordance::Denied(DelegationDenial::CollectionNotAllowed { collection: 1 })
    );
}

#[test]
fn seeded_delegation_policy_refuses_unauthorized_writes() {
    let rename_bytes = rename_note_form();
    let check_bytes = check_open_form();
    let multi_bytes = two_collection_form();
    let rename_form = Form::decode(&rename_bytes).unwrap();
    let check_form = Form::decode(&check_bytes).unwrap();
    let multi_form = Form::decode(&multi_bytes).unwrap();

    let mut store = MemStore::new();
    store.insert(
        0,
        1,
        [
            (0, OwnedValue::Text("Old".into())),
            (1, OwnedValue::Text("open".into())),
        ],
    );
    store.insert(2, 1, [(0, OwnedValue::Int(1)), (1, OwnedValue::Int(2))]);
    store.insert(1, 2, [(0, OwnedValue::Int(3))]);

    let args = [Value::Int(1), Value::Text("New")];
    let read_args = [Value::Int(1)];
    let multi_args = [Value::Int(1), Value::Int(2)];
    let mut eval = Evaluation::new();

    // 1. ReadOnlyOnly denies writes statically with zero snapshot reads, allows reads.
    let ro_policy = DelegationPolicy {
        ceiling: EffectCeiling::ReadOnlyOnly,
        allowed_collections: Some(&[0]),
        max_changed_rows: 0,
        max_changed_fields: 0,
    };
    store.key_calls.set(0);
    let res = without_alloc(|| {
        authorize_and_evaluate(&rename_form, &args, &&store, &ro_policy, None, &mut eval).unwrap()
    });
    assert_eq!(res, Err(DelegationDenial::WriteNotPermitted));
    assert_eq!(store.key_calls.get(), 0);

    let ok_read = without_alloc(|| {
        authorize_and_evaluate(
            &check_form,
            &read_args,
            &&store,
            &ro_policy,
            None,
            &mut eval,
        )
        .unwrap()
    });
    assert_eq!(ok_read.unwrap().verdict, Verdict::Unchanged);

    // 2. RequireReceiptForWrites denies missing receipt statically, allows ReadOnly without receipt.
    let receipt_policy = DelegationPolicy {
        ceiling: EffectCeiling::RequireReceiptForWrites,
        allowed_collections: Some(&[0]),
        max_changed_rows: 1,
        max_changed_fields: 1,
    };
    store.key_calls.set(0);
    let missing = without_alloc(|| {
        authorize_and_evaluate(
            &rename_form,
            &args,
            &&store,
            &receipt_policy,
            None,
            &mut eval,
        )
        .unwrap()
    });
    assert_eq!(missing, Err(DelegationDenial::ReceiptRequired));
    assert_eq!(store.key_calls.get(), 0);

    let ro_without_receipt = without_alloc(|| {
        authorize_and_evaluate(
            &check_form,
            &read_args,
            &&store,
            &receipt_policy,
            None,
            &mut eval,
        )
        .unwrap()
    });
    assert!(ro_without_receipt.is_ok());

    // 3. CollectionNotAllowed denies both authorize_and_evaluate and dry_run_authorized statically.
    store.key_calls.set(0);
    let disallowed = without_alloc(|| {
        dry_run_authorized(
            &multi_form,
            &multi_args,
            &&store,
            &receipt_policy,
            &mut eval,
        )
        .unwrap()
    });
    assert_eq!(
        disallowed,
        Err(DelegationDenial::CollectionNotAllowed { collection: 1 })
    );
    assert_eq!(store.key_calls.get(), 0);

    // 4. Valid receipt succeeds; drifted receipt clears changes and returns ReceiptDrifted.
    let preview = without_alloc(|| {
        dry_run_authorized(&rename_form, &args, &&store, &receipt_policy, &mut eval).unwrap()
    })
    .unwrap();
    let approved = without_alloc(|| {
        authorize_and_evaluate(
            &rename_form,
            &args,
            &&store,
            &receipt_policy,
            Some(preview.receipt),
            &mut eval,
        )
        .unwrap()
    });
    assert_eq!(approved, Ok(preview));
    assert_eq!(eval.changes().count(), 1);

    let wrong_receipt = CommitReceipt([0xaa; 32]);
    let drifted = without_alloc(|| {
        authorize_and_evaluate(
            &rename_form,
            &args,
            &&store,
            &receipt_policy,
            Some(wrong_receipt),
            &mut eval,
        )
        .unwrap()
    });
    assert_eq!(
        drifted,
        Err(DelegationDenial::ReceiptDrifted {
            actual_verdict: Verdict::Changed,
            actual_changed_rows: 1,
            actual_changed_fields: 1,
        })
    );
    assert_eq!(eval.changes().count(), 0);
    assert_eq!(eval.reads().count(), 1);

    // 5. RowBudgetExceeded and FieldBudgetExceeded clear changes fail-closed.
    let tight_rows = DelegationPolicy {
        ceiling: EffectCeiling::AllowBoundedWrites,
        allowed_collections: Some(&[1, 2]),
        max_changed_rows: 1,
        max_changed_fields: 10,
    };
    let over_rows = without_alloc(|| {
        authorize_and_evaluate(
            &multi_form,
            &multi_args,
            &&store,
            &tight_rows,
            None,
            &mut eval,
        )
        .unwrap()
    });
    assert_eq!(
        over_rows,
        Err(DelegationDenial::RowBudgetExceeded {
            changed_rows: 2,
            limit: 1,
        })
    );
    assert_eq!(eval.changes().count(), 0);

    let tight_fields = DelegationPolicy {
        ceiling: EffectCeiling::AllowBoundedWrites,
        allowed_collections: Some(&[1, 2]),
        max_changed_rows: 4,
        max_changed_fields: 2,
    };
    let over_fields = without_alloc(|| {
        authorize_and_evaluate(
            &multi_form,
            &multi_args,
            &&store,
            &tight_fields,
            None,
            &mut eval,
        )
        .unwrap()
    });
    assert_eq!(
        over_fields,
        Err(DelegationDenial::FieldBudgetExceeded {
            changed_fields: 3,
            limit: 2,
        })
    );
    assert_eq!(eval.changes().count(), 0);
}

#[test]
fn seeded_nonce_receipt_fails_closed_with_zero_alloc() {
    use exact_operation::{
        authorize_and_evaluate_with_nonce, dry_run_authorized_with_nonce, dry_run_with_nonce,
        probe_affordances_with_nonce, verify_receipt_with_nonce,
    };

    assert_eq!(core::mem::size_of::<Evaluation<u32>>(), 3_616);

    let rename_bytes = rename_note_form();
    let rename_form = Form::decode(&rename_bytes).unwrap();
    let mut store = MemStore::new();
    store.insert(
        0,
        1,
        [
            (0, OwnedValue::Text("Alpha".into())),
            (1, OwnedValue::Text("open".into())),
        ],
    );
    let args = [Value::Int(1), Value::Text("Beta")];
    let policy = DelegationPolicy {
        ceiling: EffectCeiling::RequireReceiptForWrites,
        allowed_collections: Some(&[0]),
        max_changed_rows: 4,
        max_changed_fields: 4,
    };
    let mut eval = Evaluation::new();

    // 1. None nonce matches LLP 1213.000 dry_run digest byte-for-byte with 0 heap allocations.
    let legacy = without_alloc(|| dry_run(&rename_form, &args, &&store, &mut eval).unwrap());
    let none_nonce = without_alloc(|| {
        dry_run_with_nonce(&rename_form, &args, &&store, None, &mut eval).unwrap()
    });
    assert_eq!(legacy, none_nonce);

    // 2. Domain separation: Some(0) != None, and Some(0) != Some(1).
    let epoch0 = without_alloc(|| {
        dry_run_authorized_with_nonce(&rename_form, &args, &&store, &policy, Some(0), &mut eval)
            .unwrap()
            .unwrap()
    });
    let epoch1 = without_alloc(|| {
        dry_run_with_nonce(&rename_form, &args, &&store, Some(1), &mut eval).unwrap()
    });
    assert_ne!(epoch0.receipt, none_nonce.receipt);
    assert_ne!(epoch0.receipt, epoch1.receipt);

    // 3. probe_affordances_with_nonce produces the identical nonce-bound receipt.
    let candidates = [Candidate {
        id: 7,
        form: &rename_form,
        arguments: &args,
    }];
    let mut probed = [ProbeEntry {
        id: 0,
        affordance: Affordance::Fault,
    }];
    let count = without_alloc(|| {
        probe_affordances_with_nonce(
            &candidates,
            &&store,
            Some(&policy),
            Some(0),
            &mut eval,
            &mut probed,
        )
        .unwrap()
    });
    assert_eq!(count, 1);
    assert_eq!(
        probed[0].affordance,
        Affordance::Ready {
            effect: EffectClass::Mutating,
            changes: true,
            changed_rows: 1,
            changed_fields: 1,
            receipt: epoch0.receipt,
        }
    );

    // 4. Matching nonce validates; mismatched nonce clears proposed changes fail-closed.
    let valid = without_alloc(|| {
        verify_receipt_with_nonce(
            &rename_form,
            &args,
            &&store,
            epoch0.receipt,
            Some(0),
            &mut eval,
        )
        .unwrap()
    });
    assert_eq!(valid, ReceiptCheck::Valid(epoch0));
    assert_eq!(eval.changes().count(), 1);

    let drifted = without_alloc(|| {
        verify_receipt_with_nonce(
            &rename_form,
            &args,
            &&store,
            epoch0.receipt,
            Some(1),
            &mut eval,
        )
        .unwrap()
    });
    assert_eq!(
        drifted,
        ReceiptCheck::Drifted {
            actual_verdict: Verdict::Changed,
            actual_changed_rows: 1,
            actual_changed_fields: 1,
        }
    );
    assert_eq!(eval.changes().count(), 0);

    // 5. authorize_and_evaluate_with_nonce refuses epoch mismatch fail-closed and clears changes.
    let denied = without_alloc(|| {
        authorize_and_evaluate_with_nonce(
            &rename_form,
            &args,
            &&store,
            &policy,
            Some(epoch0.receipt),
            Some(1),
            &mut eval,
        )
        .unwrap()
    });
    assert_eq!(
        denied,
        Err(DelegationDenial::ReceiptDrifted {
            actual_verdict: Verdict::Changed,
            actual_changed_rows: 1,
            actual_changed_fields: 1,
        })
    );
    assert_eq!(eval.changes().count(), 0);
}
