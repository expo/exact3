use exact_plan::{
    asm::Asm,
    builder::PlanBuilder,
    collection::{
        Admission, CollectionPlan, Declaration, Error, Refusal, ServedPart, DIGEST, KEY_ASCENDING,
        ORIGIN, SERVED, SERVED_DIGEST, SERVED_EXTENDED_DIGEST, SERVED_ORDER,
    },
    BindingKind, BindingsRow, FetchesId, FieldsId, Plan, RegionKind, TypeKind, Value,
};

fn build_notes(served: bool) -> (Plan, Declaration) {
    let mut b = PlanBuilder::new(1, 1);
    let string = b.primitive(TypeKind::String);
    let shape = b.record("Note", &[("id", string), ("title", string)]);
    let key = FieldsId(b.plan().types[shape.0 as usize].fields.start);
    let failure = b.record(
        "Failure",
        &[("code", string), ("message", string), ("reason", string)],
    );
    let outcome = b.option(failure);
    let bool_ty = b.primitive(TypeKind::Bool);
    let disabled = b.constant(&Value::Bool(false));
    let enabled = b.constant(&Value::Bool(true));
    let none = b.constant(&Value::Option(None));
    let pending = b.slot("notes.pending", bool_ty, enabled);
    let current = b.slot("notes.current", bool_ty, disabled);
    let collection_failure = b.slot("notes.failure", outcome, none);
    let pitch = b.constant(&Value::Number(48.0));
    let root = b.node(0, None, None, 0, &[], &[], None);
    let list = b.node(
        4,
        Some(root),
        None,
        1,
        &[
            BindingsRow {
                kind: BindingKind::Prop,
                id: 37,
                expr: enabled,
                written: true,
            },
            BindingsRow {
                kind: BindingKind::Prop,
                id: 79,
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
    if served {
        let rows = b.list(shape);
        let source = b.source("notes", &[], rows);
        b.fetch(
            source,
            "GET",
            "https://notes.test/all",
            "https://notes.test",
            &[],
            &[],
            "",
            "",
            "",
        );
    }
    (
        b.finish().unwrap(),
        Declaration {
            name: "notes".into(),
            shape,
            key,
            authority: if served { SERVED } else { ORIGIN },
            order: vec![KEY_ASCENDING],
            region,
            pitch: 48.0,
            pending,
            current,
            failure: collection_failure,
            sites: Default::default(),
            entities: vec![String::new(); 2],
            served: served.then_some(ServedPart {
                source: FetchesId(0),
                second_key: None,
                field_pointers: Vec::new(),
            }),
        },
    )
}

#[test]
fn served_extended_forms_round_trip_under_served_extended_digest() {
    let named = |reason| Error::Collection {
        name: "notes".into(),
        reason,
    };
    let (plan, mut decl) = build_notes(true);
    decl.order = vec![SERVED_ORDER];
    decl.served.as_mut().unwrap().field_pointers = vec!["".into(), "/meta/title".into()];
    let bytes = CollectionPlan::encode(&plan, std::slice::from_ref(&decl)).unwrap();
    assert_eq!(bytes[4..12], SERVED_EXTENDED_DIGEST.to_le_bytes());
    let opened = CollectionPlan::decode_extended(&bytes, Admission::Open).unwrap();
    assert_eq!(opened.declaration(), &decl);
    for read in [CollectionPlan::decode, CollectionPlan::decode_flat] {
        assert_eq!(
            read(&bytes, Admission::Open),
            Err(Error::ProductLinks {
                name: "notes".into()
            })
        );
    }

    for served in [false, true] {
        let (plan, declaration) = build_notes(served);
        let bytes = CollectionPlan::encode(&plan, &[declaration]).unwrap();
        assert_eq!(
            CollectionPlan::decode(&bytes, Admission::Open),
            CollectionPlan::decode_extended(&bytes, Admission::Open),
        );
    }

    let mut wrong = bytes.clone();
    wrong[4..12].copy_from_slice(&SERVED_DIGEST.to_le_bytes());
    assert!(CollectionPlan::decode_extended(&wrong, Admission::Open).is_err());

    let mut overlap = decl.clone();
    overlap.served.as_mut().unwrap().field_pointers = vec!["/meta".into(), "/meta/title".into()];
    assert_eq!(
        CollectionPlan::encode(&plan, &[overlap]).map(|_| ()),
        Err(named(Refusal::Source))
    );

    let mut bad_ptr = decl.clone();
    bad_ptr.served.as_mut().unwrap().field_pointers = vec!["".into(), "no-slash".into()];
    assert_eq!(
        CollectionPlan::encode(&plan, &[bad_ptr]).map(|_| ()),
        Err(named(Refusal::Source))
    );

    let mut dup_key = decl.clone();
    dup_key.served.as_mut().unwrap().second_key = Some(decl.key);
    assert_eq!(
        CollectionPlan::encode(&plan, &[dup_key]).map(|_| ()),
        Err(named(Refusal::Key))
    );

    let (origin_plan, mut origin_decl) = build_notes(false);
    origin_decl.order = vec![SERVED_ORDER];
    assert_eq!(
        CollectionPlan::encode(&origin_plan, &[origin_decl]).map(|_| ()),
        Err(named(Refusal::Order))
    );

    assert_eq!(DIGEST, 0xa37941eec83b5cef);
}

#[test]
fn a_served_plan_refuses_a_field_pointer_over_the_depth_budget() {
    let (plan, mut decl) = build_notes(true);
    let at = |decl: &mut Declaration, depth| {
        decl.served.as_mut().unwrap().field_pointers = vec!["".into(), "/x".repeat(depth)];
    };
    let near_limit = format!("{}/abc", "/x".repeat(126));
    decl.served.as_mut().unwrap().field_pointers = vec!["".into(), near_limit.clone()];
    let mut bytes = CollectionPlan::encode(&plan, std::slice::from_ref(&decl)).unwrap();
    assert!(CollectionPlan::decode_extended(&bytes, Admission::Open).is_ok());
    let offsets: Vec<_> = bytes
        .windows(near_limit.len())
        .enumerate()
        .filter_map(|(i, part)| (part == near_limit.as_bytes()).then_some(i))
        .collect();
    let [start] = offsets.as_slice() else {
        panic!("one encoded field pointer")
    };
    bytes[start + near_limit.len() - 2] = b'/';
    assert!(matches!(
        CollectionPlan::decode_extended(&bytes, Admission::Open),
        Err(Error::Collection {
            reason: Refusal::Source,
            ..
        })
    ));
    at(&mut decl, 128);
    assert_eq!(
        CollectionPlan::encode(&plan, &[decl]).map(|_| ()),
        Err(Error::Collection {
            name: "notes".into(),
            reason: Refusal::Source
        })
    );
}
