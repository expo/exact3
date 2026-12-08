//! W1 tests for Format-7 packed directory, typed header/pool masks, sparse
//! `list_maxima`, and pre-table surface/snapshot admission (`LLP 1228.000` S1 / D1).

use exact_plan::{
    asm::Asm, builder::PlanBuilder, bytes::Writer, table_id, BindingKind, BindingsRow,
    ListMaximaRow, Plan, PlanError, TypeKind, TypesId, FORMAT_DIGEST, FORMAT_VERSION, MAGIC,
};
use std::num::NonZeroU32;

fn minimal_two_table_plan() -> Plan {
    let mut b = PlanBuilder::new(0x1122_3344_5566_7788, 0);
    let text = b.str("hi");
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
    b.finish().expect("minimal plan validates")
}

/// Build raw Format-7 bytes with caller-controlled header/pool masks and directory.
fn raw_v7(
    app_id: &str,
    header_mask: u8,
    header_payload: &[u8],
    pool_mask: u8,
    pool_payload: &[u8],
    table_count: u8,
    dir_entries: &[u32],
    table_payload: &[u8],
) -> Vec<u8> {
    let mut w = Writer::default();
    w.bytes(MAGIC);
    w.u32(7);
    w.u64(FORMAT_DIGEST);
    w.u64(0);
    w.string(app_id);
    w.u8(header_mask);
    w.bytes(header_payload);
    w.u8(pool_mask);
    w.bytes(pool_payload);
    w.u8(table_count);
    for &entry in dir_entries {
        w.u32(entry);
    }
    w.bytes(table_payload);
    w.into_vec()
}

#[test]
fn format7_empty_plan_framing_and_masks() {
    assert_eq!(FORMAT_VERSION, 7);
    let empty = Plan {
        kernel_schema_digest: 0xabcd,
        ..Plan::default()
    };
    let bytes = empty.encode();
    // 24 B prefix + 4 B empty app_id + 1 B header_mask + 1 B pool_mask + 1 B table_count.
    assert_eq!(bytes.len(), 31);
    assert_eq!(&bytes[0..4], MAGIC);
    assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), 7);
    assert_eq!(
        u64::from_le_bytes(bytes[8..16].try_into().unwrap()),
        FORMAT_DIGEST
    );
    assert_eq!(
        u64::from_le_bytes(bytes[16..24].try_into().unwrap()),
        0xabcd
    );
    assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 0);
    assert_eq!(bytes[28], 0, "empty header_mask");
    assert_eq!(bytes[29], 0, "empty pool_mask");
    assert_eq!(bytes[30], 0, "empty table_count");
    // Reaches semantic validation cleanly with zero framing/directory errors.
    assert_eq!(Plan::decode(&bytes), Err(PlanError::GenericStacks));

    // PlanBuilder seeds the 8 generic font stacks (`stacks` + `stack_members` = 2 tables).
    let seeded = PlanBuilder::new(0xabcd, 0).finish().unwrap();
    let seeded_bytes = seeded.encode();
    assert_eq!(seeded_bytes[30], 2, "only stacks and stack_members emitted");
    assert_eq!(Plan::decode(&seeded_bytes).unwrap(), seeded);
}

#[test]
fn format7_refuses_noncanonical_directory_entries_and_masks() {
    // 1. Zero-row directory entry.
    let zero_rows = raw_v7(
        "",
        0,
        &[],
        0,
        &[],
        1,
        &[u32::from(table_id::TYPES) << 24],
        &[],
    );
    assert_eq!(Plan::decode(&zero_rows), Err(PlanError::BadCount(0)));

    // 2. table_id >= 128 (reserved bit 7 set).
    let high_bit = raw_v7("", 0, &[], 0, &[], 1, &[(0x80u32 << 24) | 1], &[]);
    assert!(matches!(
        Plan::decode(&high_bit),
        Err(PlanError::UnsupportedTable {
            id: 0x80,
            table: "unknown"
        })
    ));

    // 3. Unknown table_id (COUNT <= id < 128).
    let unknown_id = table_id::COUNT as u8;
    assert!(unknown_id < 128);
    let unknown = raw_v7(
        "",
        0,
        &[],
        0,
        &[],
        1,
        &[(u32::from(unknown_id) << 24) | 1],
        &[],
    );
    assert!(matches!(
        Plan::decode(&unknown),
        Err(PlanError::UnsupportedTable {
            id,
            table: "unknown"
        }) if id == unknown_id
    ));

    // 4. Duplicate table_id.
    let dup = raw_v7(
        "",
        0,
        &[],
        0,
        &[],
        2,
        &[
            (u32::from(table_id::TYPES) << 24) | 1,
            (u32::from(table_id::TYPES) << 24) | 1,
        ],
        &[],
    );
    assert!(matches!(
        Plan::decode(&dup),
        Err(PlanError::BadReference {
            table: "directory",
            field: "table_id",
            ..
        })
    ));

    // 5. Out-of-order (descending) table_id.
    let ooo = raw_v7(
        "",
        0,
        &[],
        0,
        &[],
        2,
        &[
            (u32::from(table_id::FIELDS) << 24) | 1,
            (u32::from(table_id::TYPES) << 24) | 1,
        ],
        &[],
    );
    assert!(matches!(
        Plan::decode(&ooo),
        Err(PlanError::BadReference {
            table: "directory",
            field: "table_id",
            ..
        })
    ));

    // 6. table_count > 128.
    let too_many = raw_v7("", 0, &[], 0, &[], 129, &[], &[]);
    assert_eq!(Plan::decode(&too_many), Err(PlanError::BadCount(129)));

    // 7. Max 24-bit row_count over truncated payload fails without OOM.
    let huge = raw_v7(
        "",
        0,
        &[],
        0,
        &[],
        1,
        &[(u32::from(table_id::TYPES) << 24) | 0x00ff_ffff],
        &[],
    );
    assert!(Plan::decode(&huge).is_err());

    // 8. Reserved header_mask bit 7 (bit 6 is HEADER_EXT_FEATURES per LLP 1229.003 D1.1).
    let bytes = raw_v7("", 0x80u8, &[], 0, &[], 0, &[], &[]);
    assert!(matches!(
        Plan::decode(&bytes),
        Err(PlanError::BadReference {
            table: "header",
            field: "header_mask",
            ..
        })
    ));
    // Empty EXT_FEATURES (bit 6 set with truncated/zero block) is refused.
    let bad_ext = raw_v7("", 0x40u8, &[], 0, &[], 0, &[], &[]);
    assert!(Plan::decode(&bad_ext).is_err());

    // 9. Set opt header bit with default u32::MAX (router = bit 0).
    let default_opt = raw_v7("", 1 << 0, &u32::MAX.to_le_bytes(), 0, &[], 0, &[], &[]);
    assert!(matches!(
        Plan::decode(&default_opt),
        Err(PlanError::BadReference {
            table: "header",
            field: "router",
            ..
        })
    ));

    // 10. Set string header bit with empty "" (snapshot_entry = bit 3, surface = bit 4).
    let empty_snapshot = raw_v7("", 1 << 3, &0u32.to_le_bytes(), 0, &[], 0, &[], &[]);
    assert!(matches!(
        Plan::decode(&empty_snapshot),
        Err(PlanError::BadReference {
            table: "header",
            field: "snapshot_entry",
            ..
        })
    ));
    let empty_surface = raw_v7("", 1 << 4, &0u32.to_le_bytes(), 0, &[], 0, &[], &[]);
    assert!(matches!(
        Plan::decode(&empty_surface),
        Err(PlanError::BadReference {
            table: "header",
            field: "surface",
            ..
        })
    ));

    // 11. Reserved pool_mask bits (3..=7).
    for bad_bit in [0x08u8, 0x10u8, 0x80u8] {
        let bytes = raw_v7("", 0, &[], bad_bit, &[], 0, &[], &[]);
        assert!(matches!(
            Plan::decode(&bytes),
            Err(PlanError::BadReference {
                table: "header",
                field: "pool_mask",
                ..
            })
        ));
    }

    // 12. Set pool_mask bit with zero count/length.
    for bit in 0..3u8 {
        let bytes = raw_v7("", 0, &[], 1 << bit, &0u32.to_le_bytes(), 0, &[], &[]);
        assert_eq!(Plan::decode(&bytes), Err(PlanError::BadCount(0)));
    }

    // 13. Trailing byte after the final table.
    let mut trailing = minimal_two_table_plan().encode();
    trailing.push(0xaa);
    assert_eq!(Plan::decode(&trailing), Err(PlanError::TrailingBytes(1)));
}

#[test]
fn format7_pre_table_terminal_and_snapshot_admission() {
    let mut term = minimal_two_table_plan();
    term.surface = "terminal".into();
    let term_bytes = term.encode();
    assert_eq!(Plan::decode_terminal(&term_bytes).unwrap(), term);
    assert!(matches!(
        Plan::decode(&term_bytes),
        Err(PlanError::WrongSurface { .. })
    ));

    // Pre-table refusal: corrupt table directory is never reached when surface mismatches.
    let mut header_payload = Writer::default();
    header_payload.string("terminal");
    let corrupt_term = raw_v7(
        "dev.exact.term",
        1 << 4,
        &header_payload.into_vec(),
        0,
        &[],
        129, // invalid table_count after header
        &[],
        &[],
    );
    assert!(matches!(
        Plan::decode(&corrupt_term),
        Err(PlanError::WrongSurface { .. })
    ));

    // Snapshot round-trip and pre-table refusal.
    let mut b = PlanBuilder::new(0, 0);
    let num = b.primitive(TypeKind::Number);
    let src = b.source("refresh", &[], num);
    let mut snap = b.finish().unwrap();
    snap.snapshot_entry = "widget".into();
    snap.snapshot_refresh = Some(src);
    let snap_bytes = snap.encode();
    assert_eq!(Plan::decode_snapshot(&snap_bytes, "widget").unwrap(), snap);
    assert_eq!(Plan::decode(&snap_bytes), Err(PlanError::WrongEntry));
    assert_eq!(
        Plan::decode_snapshot(&snap_bytes, "other"),
        Err(PlanError::WrongEntry)
    );
}

#[test]
fn format7_sparse_list_maxima_round_trip_and_refusals() {
    let mut b = PlanBuilder::new(0, 0);
    let num = b.primitive(TypeKind::Number);
    let plain = b.list(num);
    let bounded = b.list_with_maximum(num, NonZeroU32::new(5));
    let other_plain = b.option(bounded);
    let plan = b.finish().unwrap();
    assert_eq!(plan.types.len(), 4);
    assert_eq!(
        plan.list_maxima,
        vec![ListMaximaRow {
            ty: bounded,
            maximum: 5
        }],
        "only the bounded list type emits a sparse list_maxima row"
    );
    assert_eq!(plan.list_maximum(num), None);
    assert_eq!(plan.list_maximum(plain), None);
    assert_eq!(plan.list_maximum(bounded), NonZeroU32::new(5));
    assert_eq!(plan.list_maximum(other_plain), None);
    let decoded = Plan::decode(&plan.encode()).unwrap();
    assert_eq!(decoded, plan);

    // Zero maximum is refused.
    let mut zero_max = plan.clone();
    zero_max.list_maxima[0].maximum = 0;
    assert!(matches!(
        Plan::decode(&zero_max.encode()),
        Err(PlanError::BadReference {
            table: "list_maxima",
            row: 0,
            field: "maximum"
        })
    ));

    // Non-list type is refused.
    let mut non_list = plan.clone();
    non_list.list_maxima[0].ty = num;
    assert!(matches!(
        Plan::decode(&non_list.encode()),
        Err(PlanError::BadReference {
            table: "list_maxima",
            row: 0,
            field: "maximum"
        })
    ));

    // Unsorted / duplicate type IDs are refused.
    let mut dup = plan.clone();
    dup.list_maxima.push(ListMaximaRow {
        ty: bounded,
        maximum: 5,
    });
    assert!(matches!(
        Plan::decode(&dup.encode()),
        Err(PlanError::BadReference {
            table: "list_maxima",
            row: 1,
            field: "ty"
        })
    ));

    let mut descending = plan.clone();
    let bounded2 = {
        let mut b2 = PlanBuilder::from_plan(descending);
        let id = b2.list_with_maximum(num, NonZeroU32::new(9));
        descending = b2.finish().unwrap();
        id
    };
    assert_eq!(descending.list_maxima.len(), 2);
    descending.list_maxima.swap(0, 1);
    assert_eq!(descending.list_maxima[0].ty, bounded2);
    assert!(matches!(
        Plan::decode(&descending.encode()),
        Err(PlanError::BadReference {
            table: "list_maxima",
            row: 1,
            field: "ty"
        })
    ));
    let _ = TypesId(0);
}
