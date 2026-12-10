use exact_plan::{
    asm::Asm,
    builder::PlanBuilder,
    bytes::{Reader, Writer},
    collection::{
        Admission, CollectionPlan, Declaration, Error, Operation, Refusal, WriteSite, DIGEST,
        KEY_ASCENDING, MAGIC, ORIGIN,
    },
    BindingKind, BindingsRow, FieldsId, Opcode, Plan, RegionKind, StrId, TypeKind, Value,
};

fn base_plan(operation: Operation, named: bool, marker: [Opcode; 2]) -> (Plan, Declaration) {
    let mut b = PlanBuilder::new(1, 1);
    let string = b.primitive(TypeKind::String);
    b.primitive(TypeKind::Number);
    let bool_ty = b.primitive(TypeKind::Bool);
    let shape = b.record("Note", &[("id", string), ("title", string)]);
    let key = FieldsId(b.plan().types[shape.0 as usize].fields.start);
    let failure = b.record(
        "Failure",
        &[("code", string), ("message", string), ("reason", string)],
    );
    let outcome = b.option(failure);
    let none = b.constant(&Value::Option(None));
    let disabled = b.constant(&Value::Bool(false));
    let enabled = b.constant(&Value::Bool(true));
    let pitch = b.constant(&Value::Number(48.0));
    let pending = b.slot("notes.pending", bool_ty, enabled);
    let current = b.slot("notes.current", bool_ty, disabled);
    let collection_failure = b.slot("notes.failure", outcome, none);
    let result = named.then(|| b.slot("saved", outcome, none));
    let result_pending = named.then(|| b.slot("saved.pending", bool_ty, disabled));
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

    let draft_shape = b.record("NoteDraft", &[("title", string)]);
    let argument = match operation {
        Operation::Add => {
            let mut a = Asm::new();
            a.str(b.str("Draft")).record(draft_shape);
            b.code(a)
        }
        Operation::Put | Operation::Set => {
            let mut a = Asm::new();
            a.str(b.str("id")).str(b.str("Edit")).record(shape);
            b.code(a)
        }
        Operation::Remove => b.constant(&Value::str("id")),
    };
    let mut body = Asm::new();
    body.str(StrId(0))
        .simple(Opcode::Pop)
        .simple(marker[0])
        .simple(marker[1]);
    if marker[1] == Opcode::BindLocal {
        body.drop_local();
    }
    let body = b.code(body);
    let action = b.action("write", &[], &[], body);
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
        failure: collection_failure,
        sites: vec![WriteSite {
            action,
            statement_offset: 6,
            operation,
            argument,
            result,
            pending: result_pending,
        }]
        .into(),
        entities: vec![String::new(); 2],
        served: None,
    };
    (b.finish().unwrap(), decl)
}

fn patch_marker_pop_to_bind(bytes: &[u8]) -> Vec<u8> {
    let mut r = Reader::new(bytes);
    assert_eq!(r.bytes(4).unwrap(), MAGIC);
    assert_eq!(r.u64().unwrap(), DIGEST);
    let block_len = r.u32().unwrap();
    let block = r.bytes(block_len as usize).unwrap();
    let body_len = r.u32().unwrap();
    let mut body = r.bytes(body_len as usize).unwrap().to_vec();
    let pat = [Opcode::Pop as u8, Opcode::None as u8, Opcode::Pop as u8];
    let pat_unit = [Opcode::Pop as u8, Opcode::Unit as u8, Opcode::Pop as u8];
    let at = body
        .windows(3)
        .position(|w| w == pat || w == pat_unit)
        .expect("marker pattern")
        + 2;
    body[at] = Opcode::BindLocal as u8;
    let mut w = Writer::default();
    w.bytes(MAGIC);
    w.u64(DIGEST);
    w.u32(block.len() as u32);
    w.bytes(block);
    w.u32(body.len() as u32);
    w.bytes(&body);
    w.into_vec()
}

#[test]
fn only_a_named_add_site_may_bind_its_made_key_at_the_marker() {
    let (plan, decl) = base_plan(Operation::Add, true, [Opcode::None, Opcode::BindLocal]);
    let encoded = CollectionPlan::encode(&plan, std::slice::from_ref(&decl)).unwrap();
    assert!(CollectionPlan::decode(&encoded, Admission::Open).is_ok());

    let expected = Err(Error::Collection {
        name: "notes".into(),
        reason: Refusal::Statement,
    });
    for (op, named, first) in [
        (Operation::Add, false, Opcode::Unit),
        (Operation::Put, true, Opcode::None),
        (Operation::Set, true, Opcode::None),
        (Operation::Remove, true, Opcode::None),
    ] {
        // Direct encode of a disallowed `BindLocal` marker is refused.
        let (bad_plan, bad_decl) = base_plan(op, named, [first, Opcode::BindLocal]);
        assert_eq!(
            CollectionPlan::encode(&bad_plan, std::slice::from_ref(&bad_decl)).map(|_| ()),
            expected,
            "{op:?} named={named} encode"
        );
        // Decode of a valid envelope patched in place to `BindLocal` is refused too.
        let (valid_plan, valid_decl) = base_plan(op, named, [first, Opcode::Pop]);
        let valid_bytes =
            CollectionPlan::encode(&valid_plan, std::slice::from_ref(&valid_decl)).unwrap();
        let tampered = patch_marker_pop_to_bind(&valid_bytes);
        assert_eq!(
            CollectionPlan::decode(&tampered, Admission::Open).map(|_| ()),
            expected,
            "{op:?} named={named} decode"
        );
    }
}

#[test]
fn seeded_collection_body_refuses_component_and_frame_tables() {
    use exact_plan::{
        asm::Asm,
        builder::PlanBuilder,
        bytes::Writer,
        collection::{
            Admission, CollectionPlan, Declaration, Error, DIGEST, KEY_ASCENDING, MAGIC, ORIGIN,
        },
        table_id, ActionsRange, ArmsId, ArmsRange, BindingKind, BindingsRow, ComponentDefFramesRow,
        ComponentDefsId, ComponentDefsRow, DerivesRange, FieldsId, PlanError, RegionKind,
        RegionsId, RegionsRow, SlotsRange, StrId, TypeKind, Value,
    };
    let mut b = PlanBuilder::new(1, 1);
    let string = b.primitive(TypeKind::String);
    let shape = b.record("Note", &[("id", string)]);
    let key = FieldsId(b.plan().types[shape.0 as usize].fields.start);
    let unit = b.constant(&Value::Unit);
    let failure = b.record(
        "Failure",
        &[("code", string), ("message", string), ("reason", string)],
    );
    let outcome = b.option(failure);
    let none = b.constant(&Value::Option(None));
    let bool_ty = b.primitive(TypeKind::Bool);
    let disabled = b.constant(&Value::Bool(false));
    let enabled = b.constant(&Value::Bool(true));
    let pending = b.slot("notes.pending", bool_ty, enabled);
    let current = b.slot("notes.current", bool_ty, disabled);
    let collection_failure = b.slot("notes.failure", outcome, none);
    let pitch = b.constant(&Value::Number(48.0));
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
    let mut plan = b.finish().unwrap();

    let arm_id = ArmsId(plan.arms.len() as u32);
    let region_id = RegionsId(plan.regions.len() as u32);
    plan.arms.push(exact_plan::ArmsRow { region: region_id });
    plan.regions.push(RegionsRow {
        kind: RegionKind::Each,
        parent: None,
        arm: None,
        order: 0,
        subject: unit,
        key: unit,
        arms: ArmsRange {
            start: arm_id.0,
            len: 1,
        },
    });
    plan.component_defs.push(ComponentDefsRow {
        name: StrId(0),
        arm: arm_id,
        props: DerivesRange { start: 0, len: 0 },
    });
    plan.component_def_frames.push(ComponentDefFramesRow {
        def: ComponentDefsId(0),
        slots: SlotsRange { start: 0, len: 0 },
        action_props: ActionsRange { start: 0, len: 0 },
    });
    plan.validate().unwrap();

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
        failure: collection_failure,
        sites: Default::default(),
        entities: vec![String::new()],
        served: None,
    };
    let mut block = Writer::default();
    block.u8(1);
    block.string(&decl.name);
    block.u32(decl.shape.0);
    block.u32(decl.key.0);
    block.u8(decl.authority);
    block.u8(decl.order.len() as u8);
    block.bytes(&decl.order);
    block.u32(decl.region.0);
    block.f64(decl.pitch);
    block.u32(decl.pending.0);
    block.u32(decl.current.0);
    block.u32(decl.failure.0);
    block.u32(0);
    block.u32(1);
    block.string("");
    let block = block.into_vec();
    let body = plan.encode();
    let mut env = Writer::default();
    env.bytes(MAGIC);
    env.u64(DIGEST);
    env.u32(block.len() as u32);
    env.bytes(&block);
    env.u32(body.len() as u32);
    env.bytes(&body);
    let env = env.into_vec();
    assert_eq!(
        CollectionPlan::decode(&env, Admission::Open),
        Err(Error::Format(PlanError::UnadmittedTable {
            id: table_id::COMPONENT_DEFS,
            table: "component_defs",
        }))
    );
}
