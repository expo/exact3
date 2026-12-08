//! W1 tests for `LLP 1228.001` D2 / S1: lossless Format-7 `collections` tables,
//! `RegionKind::CollectionEach`, `CollectionWrite`/`CollectionStatus`, durable
//! `schema_digest` invariance, and `plan::verify` refusal rules.

use exact_plan::{
    asm::Asm,
    builder::PlanBuilder,
    collection::{
        encode_origin_order, AccountPartition, Admission, CollectionPlan, Declaration, Operation,
        Paging, ServedPart, WriteSite, ORIGIN, SERVED, SERVED_ORDER,
    },
    collection_v7::{
        collection_schema_digest, pack_collection_status, pack_write_site_status,
        unpack_collection_status, CollectionFacet, CollectionStatusTarget, CollectionWriteFacet,
    },
    verify::{VerifiedPlan, VerifyError, VerifyMode},
    BindingKind, BindingsRow, CollectionAccountPolicy, CollectionAuthority, CollectionOrderKind,
    CollectionPagingKind, CollectionWriteVerb, CollectionWritesRow, CollectionsId, CollectionsRow,
    FetchesId, Opcode, Plan, RegionKind, TypeKind, Value,
};

fn build_origin_collection_plan(projected: bool, account: bool) -> CollectionPlan {
    let mut b = PlanBuilder::new(0, 0);
    let str_ty = b.primitive(TypeKind::String);
    let num_ty = b.primitive(TypeKind::Number);
    let bool_ty = b.primitive(TypeKind::Bool);
    let fail_rec = b.record(
        "Failure",
        &[("code", str_ty), ("message", str_ty), ("reason", str_ty)],
    );
    let fail_ty = b.option(fail_rec);
    let row_ty = b.record(
        "Note",
        &[
            ("id", str_ty),
            ("title", str_ty),
            ("rank", num_ty),
            ("body", str_ty),
        ],
    );
    let draft_add = b.record(
        "#collection-add",
        &[("title", str_ty), ("rank", num_ty), ("body", str_ty)],
    );
    // Nonadjacent Set fields: key (0 = id) + field 1 (title) + field 3 (body) — skipping field 2 (rank)!
    let draft_set = b.record(
        "#collection-set",
        &[("id", str_ty), ("title", str_ty), ("body", str_ty)],
    );

    let yes = b.constant(&Value::Bool(true));
    let no = b.constant(&Value::Bool(false));
    let none = b.constant(&Value::Option(None));
    let pending = b.slot("#collection:pending:notes", bool_ty, yes);
    let current = b.slot("#collection:current:notes", bool_ty, no);
    let failure = b.slot("#collection:failure:notes", fail_ty, none);

    let write_a_pending = b.slot("#collection:pending:createNote", bool_ty, no);
    let write_a_failure = b.slot("#collection:failure:createNote", fail_ty, none);
    let write_b_pending = b.slot("#collection:pending:editNote", bool_ty, no);
    let write_b_failure = b.slot("#collection:failure:editNote", fail_ty, none);
    let empty_str = b.constant(&Value::str(""));
    let last_id = b.slot("lastId", str_ty, empty_str);

    if account {
        let acct_ty = b.record(
            "Account",
            &[("state", str_ty), ("subject", str_ty), ("error", str_ty)],
        );
        let _acct_src = b.source("exactAccount", &[], acct_ty);
        b.resource("account", "exactAccount", &[], acct_ty, None);
    }

    let mut add_arg = Asm::new();
    add_arg
        .str(b.str("First"))
        .number(1.0)
        .str(b.str("Body"))
        .record(draft_add);
    let add_arg_code = b.code(add_arg);

    let mut set_arg = Asm::new();
    set_arg
        .str(b.str("k1"))
        .str(b.str("Updated"))
        .str(b.str("NewBody"))
        .record(draft_set);
    let set_arg_code = b.code(set_arg);

    let mut action_body = Asm::new();
    let add_off = action_body.position();
    action_body.simple(Opcode::None).bind_local();
    action_body.load_local(0).store_slot(last_id);
    let set_off = action_body.position();
    action_body.simple(Opcode::None).simple(Opcode::Pop);
    action_body.drop_local();
    let action_code = b.code(action_body);
    let action = b.action("save", &[], &[last_id], action_code);

    let mut status_read = Asm::new();
    status_read.load_slot(write_a_pending);
    let status_expr = b.code(status_read);
    let pitch_code = b.constant(&Value::Number(52.0));
    let root = b.node(
        0,
        None,
        None,
        0,
        &[BindingsRow {
            kind: BindingKind::Prop,
            id: 1,
            expr: status_expr,
            written: true,
        }],
        &[],
        None,
    );
    let list = b.node(
        4,
        Some(root),
        None,
        0,
        &[
            BindingsRow {
                kind: BindingKind::Prop,
                id: 37,
                expr: yes,
                written: true,
            },
            BindingsRow {
                kind: BindingKind::Prop,
                id: 79,
                expr: pitch_code,
                written: true,
            },
        ],
        &[],
        None,
    );
    let mut empty = Asm::new();
    empty.list(0);
    let empty_code = b.code(empty);
    let mut item_key = Asm::new();
    item_key.load_item(0).field(0);
    let key_code = b.code(item_key);
    let (region, _) = b.region(
        RegionKind::Each,
        Some(list),
        None,
        0,
        empty_code,
        key_code,
        1,
    );

    let mut plan = b.finish().expect("valid base plan");
    plan.app_id = "dev.exact.test.collection-v7".into();
    let fields = plan.type_(row_ty).fields;
    let key_field = fields.iter().next().unwrap();
    let rank_field = fields.iter().nth(2).unwrap();
    let order = if projected {
        encode_origin_order(key_field, rank_field, true)
    } else {
        encode_origin_order(key_field, key_field, false)
    };
    let decl = Declaration {
        name: "notes".into(),
        shape: row_ty,
        key: key_field,
        authority: ORIGIN,
        order,
        region,
        pitch: 52.0,
        pending,
        current,
        failure,
        sites: vec![
            WriteSite {
                action,
                statement_offset: add_off,
                operation: Operation::Add,
                argument: add_arg_code,
                result: Some(write_a_failure),
                pending: Some(write_a_pending),
            },
            WriteSite {
                action,
                statement_offset: set_off,
                operation: Operation::Set,
                argument: set_arg_code,
                result: Some(write_b_failure),
                pending: Some(write_b_pending),
            },
        ]
        .into(),
        entities: vec!["Note".into(), String::new(), String::new(), String::new()],
        served: None,
    };
    let (cp, bytes) = if account {
        CollectionPlan::from_plan_account(plan, decl, &AccountPartition::keep_sealed())
            .expect("account origin envelope")
    } else {
        CollectionPlan::from_plan(plan, decl).expect("origin envelope")
    };
    let _ = bytes;
    cp
}

fn build_served_paged_plan(body_cursor: bool) -> CollectionPlan {
    let mut b = PlanBuilder::new(0, 0);
    let str_ty = b.primitive(TypeKind::String);
    let num_ty = b.primitive(TypeKind::Number);
    let bool_ty = b.primitive(TypeKind::Bool);
    let fail_rec = b.record(
        "Failure",
        &[("code", str_ty), ("message", str_ty), ("reason", str_ty)],
    );
    let fail_ty = b.option(fail_rec);
    let row_ty = b.record(
        "Item",
        &[("id", str_ty), ("rev", num_ty), ("label", str_ty)],
    );
    let list_ty = b.list(row_ty);
    let src = b.source("items", &[], list_ty);
    b.fetch(
        src,
        "GET",
        "https://api.example/items",
        "https://api.example",
        &[],
        &[],
        "",
        "",
        "/items",
    );
    let fetch = FetchesId(0);

    let yes = b.constant(&Value::Bool(true));
    let no = b.constant(&Value::Bool(false));
    let none = b.constant(&Value::Option(None));
    let pending = b.slot("#collection:pending:items", bool_ty, yes);
    let current = b.slot("#collection:current:items", bool_ty, no);
    let failure = b.slot("#collection:failure:items", fail_ty, none);

    let pitch_code = b.constant(&Value::Number(44.0));
    let root = b.node(0, None, None, 0, &[], &[], None);
    let list = b.node(
        4,
        Some(root),
        None,
        0,
        &[
            BindingsRow {
                kind: BindingKind::Prop,
                id: 37,
                expr: yes,
                written: true,
            },
            BindingsRow {
                kind: BindingKind::Prop,
                id: 79,
                expr: pitch_code,
                written: true,
            },
        ],
        &[],
        None,
    );
    let mut empty = Asm::new();
    empty.list(0);
    let empty_code = b.code(empty);
    let colon = b.str(":");
    let mut item_key = Asm::new();
    exact_plan::collection::composite_key::<()>(&mut item_key, colon, |asm, part| {
        asm.load_item(0).field(part as u16);
        Ok(part == 0)
    })
    .unwrap();
    let key_code = b.code(item_key);
    let (region, _) = b.region(
        RegionKind::Each,
        Some(list),
        None,
        0,
        empty_code,
        key_code,
        1,
    );

    let mut plan = b.finish().expect("valid served base plan");
    plan.app_id = "dev.exact.test.served-v7".into();
    let fields = plan.type_(row_ty).fields;
    let key_field = fields.iter().next().unwrap();
    let second_key = fields.iter().nth(1).unwrap();
    let decl = Declaration {
        name: "items".into(),
        shape: row_ty,
        key: key_field,
        authority: SERVED,
        order: vec![SERVED_ORDER],
        region,
        pitch: 44.0,
        pending,
        current,
        failure,
        sites: Vec::new().into(),
        entities: vec![String::new(); 3],
        served: Some(ServedPart {
            source: fetch,
            second_key: Some(second_key),
            field_pointers: vec!["/meta/id".into(), String::new(), "/text/label".into()],
        }),
    };
    let paging = if body_cursor {
        Paging::new(25, Some(("/next".into(), "cursor".into())))
    } else {
        Paging::new(10, None)
    };
    let (cp, bytes) = CollectionPlan::from_plan_paged(plan, decl, &paging).expect("paged envelope");
    let (decoded, _) = CollectionPlan::decode_paged(&bytes, Admission::Open).expect("decode paged");
    assert_eq!(cp.declaration().name, decoded.declaration().name);
    decoded
}

#[test]
fn lossless_format7_lift_preserves_origin_served_paged_account_and_digest_invariance() {
    let origin_default = build_origin_collection_plan(false, false);
    let origin_projected = build_origin_collection_plan(true, false);
    let origin_account = build_origin_collection_plan(false, true);
    let served_link = build_served_paged_plan(false);
    let served_cursor = build_served_paged_plan(true);

    let p_default = origin_default
        .to_format7_plan()
        .expect("lift default origin");
    let p_projected = origin_projected
        .to_format7_plan()
        .expect("lift projected origin");
    let p_account = origin_account
        .to_format7_plan()
        .expect("lift account origin");
    let p_link = served_link
        .to_format7_plan()
        .expect("lift link paged served");
    let p_cursor = served_cursor
        .to_format7_plan()
        .expect("lift cursor paged served");

    for (label, plan) in [
        ("origin-default", &p_default),
        ("origin-projected", &p_projected),
        ("origin-account", &p_account),
        ("served-link", &p_link),
        ("served-cursor", &p_cursor),
    ] {
        let encoded = plan.encode();
        let decoded = Plan::decode(&encoded).unwrap_or_else(|e| panic!("{label}: decode: {e:?}"));
        VerifiedPlan::verify(decoded, VerifyMode::LegacyScnfExempt)
            .unwrap_or_else(|e| panic!("{label}: verify: {e:?}"));
    }

    // 1. Durable schema_digest is invariant across sort-order changes and paging changes!
    assert_eq!(
        p_default.collections[0].schema_digest, p_projected.collections[0].schema_digest,
        "schema_digest must NOT depend on sort order"
    );
    assert_eq!(
        p_link.collections[0].schema_digest, p_cursor.collections[0].schema_digest,
        "schema_digest must NOT depend on paging"
    );
    // Seeded check: changing durable storage identity (collection name) MUST change schema_digest!
    let col = &p_default.collections[0];
    let changed = collection_schema_digest(
        &p_default.app_id,
        "renamed_notes",
        &p_default,
        col.row_type,
        col.key_field,
        &[(0, "Note")],
    );
    assert_ne!(changed, col.schema_digest);

    // 2. Origin preserves RegionKind::CollectionEach, projected order, account policy,
    //    distinct site_groups for two named writes, and nonadjacent Set field ordinals [1, 3]!
    assert_eq!(
        p_default.region(p_default.collections[0].region).kind,
        RegionKind::CollectionEach
    );
    assert_eq!(
        p_projected.collections[0].order_kind,
        CollectionOrderKind::FieldDesc
    );
    assert_eq!(
        p_account.collections[0].account_policy,
        CollectionAccountPolicy::AccountPartition
    );
    assert_eq!(p_default.collection_writes.len(), 2);
    assert_eq!(
        p_default.collection_writes[0].verb,
        CollectionWriteVerb::Add
    );
    assert_eq!(
        p_default.collection_writes[1].verb,
        CollectionWriteVerb::Set
    );
    assert_ne!(
        p_default.collection_writes[0].site_group, p_default.collection_writes[1].site_group,
        "two independently named writes must have distinct site_groups"
    );
    let set_ords: Vec<u16> = p_default.collection_writes[1]
        .set_fields
        .iter()
        .map(|id| p_default.collection_set_fields[id.0 as usize].field_ordinal)
        .collect();
    assert_eq!(set_ords, vec![1, 3], "nonadjacent Set ordinals preserved");

    // 3. Served paged preserves composite key, field pointers, ServedOrder, and cursor metadata!
    let sc = &p_cursor.collections[0];
    assert_eq!(sc.authority, CollectionAuthority::Served);
    assert_eq!(sc.order_kind, CollectionOrderKind::ServedOrder);
    assert!(sc.served_fetch.is_some());
    assert!(sc.second_key.is_some());
    assert_eq!(sc.field_pointers.len, 3);
    assert_eq!(sc.paging_kind, CollectionPagingKind::BodyCursor);
    assert_eq!(p_cursor.str(sc.paging_cursor_pointer.unwrap()), "/next");
    assert_eq!(p_cursor.str(sc.paging_query_param.unwrap()), "cursor");
    assert_eq!(sc.paging_max_pages, 25);
    assert_eq!(
        p_link.collections[0].paging_kind,
        CollectionPagingKind::Link
    );
    assert_eq!(p_link.collections[0].paging_max_pages, 10);

    // 4. Packed CollectionStatus round-trip check.
    let col_packed = pack_collection_status(0, CollectionFacet::Usable).unwrap();
    assert_eq!(
        unpack_collection_status(col_packed),
        Some(CollectionStatusTarget::Collection {
            collection_id: 0,
            facet: CollectionFacet::Usable
        })
    );
    let site_packed = pack_write_site_status(1, CollectionWriteFacet::Failed).unwrap();
    assert_eq!(
        unpack_collection_status(site_packed),
        Some(CollectionStatusTarget::WriteSite {
            site_group: 1,
            facet: CollectionWriteFacet::Failed
        })
    );
}

#[test]
fn verify_refuses_collection_write_in_expr_init_callback_or_on_served_collection() {
    let base = build_origin_collection_plan(false, false)
        .to_format7_plan()
        .expect("base v7 origin");

    // 1. CollectionWrite inside an Expr (binding) MUST fail DisallowedOpcode!
    let mut expr_bad = base.clone();
    let mut bad_asm = Asm::new();
    bad_asm.simple(Opcode::Unit).collection_write(0);
    let bad_bytes = bad_asm.finish();
    let off = expr_bad.code.len() as u32;
    let mut pool = expr_bad.code.into_owned();
    pool.extend_from_slice(&bad_bytes);
    expr_bad.code = pool.into();
    let mut bindings: Vec<_> = expr_bad.bindings.iter().collect();
    bindings[0].expr = exact_plan::Code {
        offset: off,
        len: bad_bytes.len() as u32,
    };
    expr_bad.bindings = exact_plan::Rows::from(bindings);
    assert!(
        matches!(
            VerifiedPlan::verify(expr_bad, VerifyMode::LegacyScnfExempt),
            Err(VerifyError::DisallowedOpcode {
                op: Opcode::CollectionWrite,
                ..
            })
        ),
        "CollectionWrite inside Expr binding must fail plan::verify"
    );

    // 2. CollectionWrite inside a Map callback of a Turn MUST fail EffectInCallback!
    let mut cb_bad = base.clone();
    let mut cb_asm = Asm::new();
    let cb_end = cb_asm.label();
    cb_asm.list(0).each_item(Opcode::Map, cb_end);
    cb_asm.load_local(0).collection_write(0);
    cb_asm.place(cb_end).simple(Opcode::Pop);
    let cb_bytes = cb_asm.finish();
    let off = cb_bad.code.len() as u32;
    let mut pool = cb_bad.code.into_owned();
    pool.extend_from_slice(&cb_bytes);
    cb_bad.code = pool.into();
    cb_bad.actions[0].body = exact_plan::Code {
        offset: off,
        len: cb_bytes.len() as u32,
    };
    assert!(
        matches!(
            VerifiedPlan::verify(cb_bad, VerifyMode::LegacyScnfExempt),
            Err(VerifyError::EffectInCallback {
                op: Opcode::CollectionWrite,
                ..
            })
        ),
        "CollectionWrite inside Map callback must fail plan::verify"
    );

    // 3. CollectionWrite targeting a Served collection MUST fail validate_collections!
    let mut served_bad = build_served_paged_plan(false)
        .to_format7_plan()
        .expect("served v7");
    served_bad.collection_writes.push(CollectionWritesRow {
        collection: CollectionsId(0),
        site_group: 0,
        verb: CollectionWriteVerb::Remove,
        arg_type: served_bad.field(served_bad.collections[0].key_field).ty,
        set_fields: Default::default(),
    });
    assert!(
        matches!(
            VerifiedPlan::verify(served_bad, VerifyMode::LegacyScnfExempt),
            Err(VerifyError::BadCollection { .. })
        ),
        "CollectionWrite on Served collection must fail plan::verify"
    );

    // 4. Invalid CollectionStatus facet / out-of-range target MUST fail BadCollectionStatus!
    let mut status_bad = base.clone();
    let mut st_asm = Asm::new();
    st_asm.collection_status(0x7000); // invalid facet 7
    let st_bytes = st_asm.finish();
    let off = status_bad.code.len() as u32;
    let mut pool = status_bad.code.into_owned();
    pool.extend_from_slice(&st_bytes);
    status_bad.code = pool.into();
    let mut bindings: Vec<_> = status_bad.bindings.iter().collect();
    bindings[0].expr = exact_plan::Code {
        offset: off,
        len: st_bytes.len() as u32,
    };
    status_bad.bindings = exact_plan::Rows::from(bindings);
    assert!(
        matches!(
            VerifiedPlan::verify(status_bad, VerifyMode::LegacyScnfExempt),
            Err(VerifyError::BadCollectionStatus { packed: 0x7000, .. })
        ),
        "invalid CollectionStatus facet must fail plan::verify"
    );

    // 5. Seeded check: CollectionStatus with non-empty collections must also reject unknown site_group.
    let mut missing_site = base.clone();
    let mut ms_asm = Asm::new();
    ms_asm.collection_status(pack_write_site_status(99, CollectionWriteFacet::Pending).unwrap());
    let ms_bytes = ms_asm.finish();
    let off = missing_site.code.len() as u32;
    let mut pool = missing_site.code.into_owned();
    pool.extend_from_slice(&ms_bytes);
    missing_site.code = pool.into();
    let mut bindings: Vec<_> = missing_site.bindings.iter().collect();
    bindings[0].expr = exact_plan::Code {
        offset: off,
        len: ms_bytes.len() as u32,
    };
    missing_site.bindings = exact_plan::Rows::from(bindings);
    assert!(
        matches!(
            VerifiedPlan::verify(missing_site, VerifyMode::LegacyScnfExempt),
            Err(VerifyError::BadCollectionStatus { .. })
        ),
        "out-of-range CollectionStatus site_group must fail plan::verify"
    );

    // Keep unused CollectionsRow import check clean.
    let _ = std::mem::size_of::<CollectionsRow>();
}
