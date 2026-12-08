//! End-to-end W1 execution tests for `StoreLocal(u16)`, `AbortTurn` rollback
//! (including staged `CollectionWrite`, `Add` draw cursors, `StoreSlot`, and `Send`),
//! structured `returned: bool` early return, and `IfSomeUnwrap`/`IfSomeDiscard`
//! (`LLP 1228.001` S2).

use super::*;
use exact_core_eval::CollectionWriteIntent;
use exact_core_plan::{CollectionEditDelivery, CollectionPort};
use exact_plan::asm::Asm;
use exact_plan::collection_v7::collection_schema_digest;
use exact_plan::verify::{VerifiedPlan, VerifyMode};
use exact_plan::{
    CollectionAccountPolicy, CollectionAuthority, CollectionOrderKind, CollectionPagingKind,
    CollectionWriteVerb, CollectionWritesRow, CollectionsId, CollectionsRow, Opcode, RegionKind,
    SlotsId, TypeKind, Value,
};
use std::collections::BTreeMap;

struct Fixed;
impl Platform for Fixed {
    fn measure(&self, text: &str, size: f32, _: f32) -> Metrics {
        Metrics::new(text.chars().count() as f32 * size * 0.5, size, size * 0.8)
    }
}
impl StyledPlatform for Fixed {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        let size = r.runs.first().map_or(16., |run| run.style.font_size);
        Platform::measure(self, &text, size, f32::INFINITY)
    }
}

fn host() -> HostInputs {
    HostInputs {
        viewport: DEFAULT_VIEWPORT,
        platform: Box::new(Fixed),
        column: exact_kernel::style::metrics::Column::Web,
    }
}

fn compile(source: &str) -> Plan {
    let compiled = contract::compile(source).expect("compile fixture");
    Plan::decode(&compiled.encode()).expect("decode fixture")
}

fn slot_id(plan: &Plan, name: &str) -> SlotsId {
    SlotsId(
        plan.slots
            .iter()
            .position(|s| plan.str(s.name) == name)
            .expect("slot") as u32,
    )
}

fn action_idx(plan: &Plan, name: &str) -> usize {
    plan.actions
        .iter()
        .position(|a| plan.str(a.name) == name)
        .expect("action")
}

fn append_code(plan: &mut Plan, asm: Asm) -> exact_plan::Code {
    let bytes = asm.finish();
    let offset = plan.code.len() as u32;
    let mut pool = plan.code.to_vec();
    pool.extend_from_slice(&bytes);
    plan.code = std::borrow::Cow::Owned(pool);
    exact_plan::Code {
        offset,
        len: bytes.len() as u32,
    }
}

fn intern(plan: &mut Plan, s: &str) -> exact_plan::StrId {
    let existing = plan.strings.iter().position(|x| x == s);
    if let Some(i) = existing {
        exact_plan::StrId(i as u32)
    } else {
        let id = exact_plan::StrId(plan.strings.len() as u32);
        plan.strings.push(s.to_owned());
        id
    }
}

fn find_node(engine: &mut CoreEngine, id: &str) -> u32 {
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find { test_id: id.into() }) else {
        panic!("find {id}");
    };
    node
}

/// W1(c.1 & c.2): Hand-assembled Format-7 `StoreLocal` overlapping two-`if`
/// (all 4 truth-table rows, zero writes when both false) AND structured
/// `returned: bool` early return.
#[test]
fn store_local_two_if_and_structured_early_return_execute_strict_scnf() {
    let mut plan = compile(
        r#"component App
  state a = false
  state b = false
  state stop = false
  state x = 10
  action toggleA
    a = !a
  action toggleB
    b = !b
  action toggleStop
    stop = !stop
  action resetX
    x = 10
  action runTwoIf
    x = x
  action runEarlyReturn
    x = 42
  view
    column
      button "A" testId="a" press=toggleA
      button "B" testId="b" press=toggleB
      button "Stop" testId="stop" press=toggleStop
      button "Reset" testId="reset" press=resetX
      button "TwoIf" testId="two-if" press=runTwoIf
      button "Early" testId="early" press=runEarlyReturn
      text `${x}`
"#,
    );

    let a_slot = slot_id(&plan, "a");
    let b_slot = slot_id(&plan, "b");
    let stop_slot = slot_id(&plan, "stop");
    let x_slot = slot_id(&plan, "x");

    // Overlapping two-if:
    //   val_x = load x; wrote_x = false;
    //   if a { val_x = 1; wrote_x = true }
    //   if b { val_x = val_x + 1; wrote_x = true }
    //   if wrote_x { store x = val_x }
    let mut two_if = Asm::new();
    let skip_a = two_if.label();
    let skip_b = two_if.label();
    let skip_store = two_if.label();
    two_if
        .load_slot(x_slot)
        .bind_local()
        .bool(false)
        .bind_local()
        .load_slot(a_slot)
        .jump_if_false(skip_a)
        .number(1.0)
        .store_local(0)
        .bool(true)
        .store_local(1)
        .place(skip_a)
        .load_slot(b_slot)
        .jump_if_false(skip_b)
        .load_local(0)
        .number(1.0)
        .simple(Opcode::Add)
        .store_local(0)
        .bool(true)
        .store_local(1)
        .place(skip_b)
        .load_local(1)
        .jump_if_false(skip_store)
        .load_local(0)
        .store_slot(x_slot)
        .place(skip_store)
        .drop_local()
        .drop_local();
    let two_if_code = append_code(&mut plan, two_if);
    let idx_two_if = action_idx(&plan, "runTwoIf");
    plan.actions[idx_two_if].body = two_if_code;

    // Structured early return via `returned: bool`:
    //   returned = false;
    //   if stop { returned = true }
    //   if !returned { store x = 42 }
    let mut early = Asm::new();
    let skip_ret = early.label();
    let skip_write = early.label();
    early
        .bool(false)
        .bind_local()
        .load_slot(stop_slot)
        .jump_if_false(skip_ret)
        .bool(true)
        .store_local(0)
        .place(skip_ret)
        .load_local(0)
        .simple(Opcode::Not)
        .jump_if_false(skip_write)
        .number(42.0)
        .store_slot(x_slot)
        .place(skip_write)
        .drop_local();
    let early_code = append_code(&mut plan, early);
    let idx_early = action_idx(&plan, "runEarlyReturn");
    plan.actions[idx_early].body = early_code;

    let plan = Plan::decode(&plan.encode()).expect("Format-7 round-trip");
    VerifiedPlan::verify(plan.clone(), VerifyMode::Strict)
        .expect("hand-assembled StoreLocal fixture must satisfy strict SCNF");

    let mut engine = CoreEngine::new(&plan, 1, host()).unwrap();
    assert_eq!(engine.open("/").unwrap(), "/");
    let btn_a = find_node(&mut engine, "a");
    let btn_b = find_node(&mut engine, "b");
    let btn_stop = find_node(&mut engine, "stop");
    let btn_reset = find_node(&mut engine, "reset");
    let btn_two_if = find_node(&mut engine, "two-if");
    let btn_early = find_node(&mut engine, "early");

    let press = |engine: &mut CoreEngine, node: u32| {
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
    };

    // (a=false, b=false): x remains 10 and ZERO slot writes are committed!
    press(&mut engine, btn_two_if);
    assert_eq!(engine.slot_by_name("x"), Some(&Value::Number(10.0)));
    assert!(
        engine.turns(0).last().expect("turn").writes.is_empty(),
        "when (!a && !b), exact-write-set epilogue must emit 0 writes"
    );

    // (a=false, b=true): x becomes 10 + 1 = 11.
    press(&mut engine, btn_b);
    press(&mut engine, btn_two_if);
    assert_eq!(engine.slot_by_name("x"), Some(&Value::Number(11.0)));

    // (a=true, b=true): x becomes 1 + 1 = 2 (second branch sees StoreLocal from first!).
    press(&mut engine, btn_a);
    press(&mut engine, btn_two_if);
    assert_eq!(engine.slot_by_name("x"), Some(&Value::Number(2.0)));

    // (a=true, b=false): x becomes 1.
    press(&mut engine, btn_b);
    press(&mut engine, btn_reset);
    press(&mut engine, btn_two_if);
    assert_eq!(engine.slot_by_name("x"), Some(&Value::Number(1.0)));

    // Early return: stop=true -> 0 writes, x stays 1.
    press(&mut engine, btn_stop);
    press(&mut engine, btn_early);
    assert_eq!(engine.slot_by_name("x"), Some(&Value::Number(1.0)));
    assert!(
        engine.turns(0).last().expect("turn").writes.is_empty(),
        "early return must emit 0 writes"
    );

    // Early return: stop=false -> x becomes 42.
    press(&mut engine, btn_stop);
    press(&mut engine, btn_early);
    assert_eq!(engine.slot_by_name("x"), Some(&Value::Number(42.0)));
}

/// W1(c.3): `AbortTurn` guard rollback AFTER a prior `CollectionWrite(0)` (Add),
/// `StoreSlot`, and `Send` MUST discard all staged intents, submit 0 edits to
/// `CollectionPort`, roll back uncommitted `Add` draw cursors so a subsequent
/// passing turn draws the identical deterministic 32-hex key, and keep the
/// session open and healthy.
#[test]
fn abort_turn_rolls_back_prior_collection_write_draws_slots_and_send() {
    let mut plan = compile(
        r#"source notify(key: string) as shape string
  url "https://api.example/notify"
component App
  state guard = false
  state count = 0
  state lastKey = ""
  mutation ping as shape string
  action allow
    guard = true
  action guardedSave
    count = count + 1
    lastKey = "placeholder"
    send ping = notify("k")
  view
    column
      button "Allow" testId="allow" press=allow
      button "Save" testId="save" press=guardedSave
      text `${count}/${lastKey}`
"#,
    );

    let str_ty = exact_plan::TypesId(
        plan.types
            .iter()
            .position(|t| t.kind == TypeKind::String)
            .expect("string type") as u32,
    );
    let field_start = plan.fields.len() as u32;
    let id_name = intern(&mut plan, "id");
    let title_name = intern(&mut plan, "title");
    plan.fields.push(exact_plan::FieldsRow {
        name: id_name,
        ty: str_ty,
    });
    plan.fields.push(exact_plan::FieldsRow {
        name: title_name,
        ty: str_ty,
    });
    let row_name = intern(&mut plan, "Note");
    let row_ty = exact_plan::TypesId(plan.types.len() as u32);
    plan.types.push(exact_plan::TypesRow {
        kind: TypeKind::Record,
        elem: None,
        fields: exact_plan::FieldsRange {
            start: field_start,
            len: 2,
        },
        name: row_name,
    });
    let draft_field_start = plan.fields.len() as u32;
    plan.fields.push(exact_plan::FieldsRow {
        name: title_name,
        ty: str_ty,
    });
    let draft_name = intern(&mut plan, "#collection-add");
    let draft_ty = exact_plan::TypesId(plan.types.len() as u32);
    plan.types.push(exact_plan::TypesRow {
        kind: TypeKind::Record,
        elem: None,
        fields: exact_plan::FieldsRange {
            start: draft_field_start,
            len: 1,
        },
        name: draft_name,
    });

    let region_id = exact_plan::RegionsId(plan.regions.len() as u32);
    let arm_id = exact_plan::ArmsId(plan.arms.len() as u32);
    plan.arms.push(exact_plan::ArmsRow { region: region_id });
    let mut unit_asm = Asm::new();
    unit_asm.simple(Opcode::Unit);
    let unit_code = append_code(&mut plan, unit_asm);
    let view = exact_plan::PlanView::new(&plan);
    let node_sites: Vec<_> = (0..plan.nodes.len())
        .map(|i| {
            let id = exact_plan::NodesId(i as u32);
            exact_plan::SitePlacement {
                parent: view.node_parent(id),
                arm: view.node_arm(id),
                order: view.node_order(id),
            }
        })
        .collect();
    let mut region_sites: Vec<_> = (0..plan.regions.len())
        .map(|i| {
            let id = exact_plan::RegionsId(i as u32);
            (
                exact_plan::SitePlacement {
                    parent: view.region_parent(id),
                    arm: view.region_arm(id),
                    order: view.region_order(id),
                },
                view.region_arms(id).to_vec(),
            )
        })
        .collect();
    plan.regions.push(exact_plan::RegionsRow {
        kind: RegionKind::CollectionEach,
        subject: unit_code,
        key: unit_code,
    });
    region_sites.push((
        exact_plan::SitePlacement {
            parent: Some(exact_plan::NodesId(0)),
            arm: None,
            order: 99,
        },
        vec![arm_id],
    ));
    plan.view = exact_plan::Rows::from(exact_plan::build_view_from_upward(
        &node_sites,
        &region_sites,
        &[],
    ));

    let col_name = intern(&mut plan, "notes");
    let key_field = exact_plan::FieldsId(field_start);
    let digest = collection_schema_digest(&plan.app_id, "notes", &plan, row_ty, key_field, &[]);
    plan.collections.push(CollectionsRow {
        name: col_name,
        authority: CollectionAuthority::Origin,
        row_type: row_ty,
        key_field,
        order_kind: CollectionOrderKind::KeyAsc,
        order_field: None,
        region: region_id,
        pitch: 44.0,
        entities: exact_plan::CollectionEntitiesRange { start: 0, len: 0 },
        schema_digest: digest,
        served_fetch: None,
        second_key: None,
        field_pointers: exact_plan::CollectionFieldPointersRange { start: 0, len: 0 },
        account_policy: CollectionAccountPolicy::None,
        paging_kind: CollectionPagingKind::None,
        paging_cursor_pointer: None,
        paging_query_param: None,
        paging_max_pages: 0,
    });
    plan.collection_writes.push(CollectionWritesRow {
        collection: CollectionsId(0),
        site_group: 0,
        verb: CollectionWriteVerb::Add,
        arg_type: draft_ty,
        set_fields: exact_plan::CollectionSetFieldsRange { start: 0, len: 0 },
    });

    let guard_slot = slot_id(&plan, "guard");
    let count_slot = slot_id(&plan, "count");
    let last_key_slot = slot_id(&plan, "lastKey");
    let title_str = intern(&mut plan, "Draft");
    let notify_str = intern(&mut plan, "notify");
    let ping_mut = exact_plan::MutationsId(0);

    // Body:
    //   let k = CollectionWrite(0, NoteDraft { title: "Draft" })
    //   StoreSlot(count, count + 1)
    //   StoreSlot(lastKey, k)
    //   Send(ping, notify(k))
    //   if !guard { AbortTurn }
    //   DropLocal(k)
    let mut save_asm = Asm::new();
    let guard_ok = save_asm.label();
    save_asm
        .str(title_str)
        .record(draft_ty)
        .collection_write(0)
        .bind_local()
        .load_slot(count_slot)
        .number(1.0)
        .simple(Opcode::Add)
        .store_slot(count_slot)
        .load_local(0)
        .store_slot(last_key_slot)
        .load_local(0)
        .send(ping_mut, notify_str, 1)
        .load_slot(guard_slot)
        .simple(Opcode::Not)
        .jump_if_false(guard_ok)
        .abort_turn()
        .place(guard_ok)
        .drop_local();
    let save_code = append_code(&mut plan, save_asm);
    let idx_save = action_idx(&plan, "guardedSave");
    plan.actions[idx_save].body = save_code;

    let plan = Plan::decode(&plan.encode()).expect("Format-7 round-trip");
    VerifiedPlan::verify(plan.clone(), VerifyMode::Strict)
        .expect("AbortTurn + CollectionWrite fixture must pass strict SCNF");

    struct DrawTrackingPort {
        cursor: u8,
        pending_draw_base: BTreeMap<u64, u8>,
        submitted: Vec<(u64, u32, Vec<CollectionWriteIntent>)>,
        rolled_back: Vec<u64>,
    }
    impl CollectionPort for DrawTrackingPort {
        fn next_add_key(&mut self, turn_id: u64, _site_group: u16, _draw_order: u16) -> [u8; 16] {
            self.pending_draw_base.entry(turn_id).or_insert(self.cursor);
            self.cursor += 1;
            [self.cursor; 16]
        }
        fn rollback_draws(&mut self, turn_id: u64) {
            if let Some(base) = self.pending_draw_base.remove(&turn_id) {
                self.cursor = base;
            }
            self.rolled_back.push(turn_id);
        }
        fn status(&self, _packed: u16) -> Value {
            Value::Bool(false)
        }
        fn submit_edit(
            &mut self,
            turn_id: u64,
            collection: u32,
            intents: &[CollectionWriteIntent],
        ) -> CollectionEditDelivery {
            self.pending_draw_base.remove(&turn_id);
            self.submitted.push((turn_id, collection, intents.to_vec()));
            CollectionEditDelivery::Committed
        }
        fn commit_concluded(&mut self, _refused: bool) {}
    }

    let port = Rc::new(RefCell::new(DrawTrackingPort {
        cursor: 0,
        pending_draw_base: BTreeMap::new(),
        submitted: Vec::new(),
        rolled_back: Vec::new(),
    }));

    let mut engine = CoreEngine::new(&plan, 1, host()).unwrap();
    assert_eq!(engine.open("/").unwrap(), "/");
    engine.set_collection_port(Some(port.clone()));
    let btn_allow = find_node(&mut engine, "allow");
    let btn_save = find_node(&mut engine, "save");

    // 1. guard == false: AbortTurn rolls back CollectionWrite, draw cursor, StoreSlot, and Send!
    assert_eq!(
        engine.post(Event::Press { node: btn_save }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::CommitRefused);
    assert!(engine.is_open(), "AbortTurn must keep session open");
    assert_eq!(engine.slot_by_name("count"), Some(&Value::Number(0.0)));
    assert_eq!(engine.slot_by_name("lastKey"), Some(&Value::str("")));
    assert!(
        engine.take_work().is_empty(),
        "AbortTurn must discard staged Send"
    );
    assert!(
        port.borrow().submitted.is_empty(),
        "AbortTurn must submit 0 edits to CollectionPort"
    );
    assert_eq!(
        port.borrow().rolled_back.len(),
        1,
        "AbortTurn must roll back uncommitted Add draws"
    );
    assert_eq!(port.borrow().cursor, 0, "draw cursor must reset to 0");

    // 2. Flip guard = true and run again: draws key 0x01*16 (identical to the rolled-back draw!).
    assert_eq!(
        engine.post(Event::Press { node: btn_allow }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(
        engine.post(Event::Press { node: btn_save }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    let expected_key = "01".repeat(16);
    assert_eq!(engine.slot_by_name("count"), Some(&Value::Number(1.0)));
    assert_eq!(
        engine.slot_by_name("lastKey"),
        Some(&Value::str(&expected_key))
    );
    assert_eq!(port.borrow().submitted.len(), 1);
    assert_eq!(engine.take_work().len(), 1);
}

/// W1(c.4): `IfSomeUnwrap` (binding unwrapped value) and `IfSomeDiscard` execute
/// identically on both `Some` and `None` under strict SCNF verification.
#[test]
fn if_some_unwrap_and_discard_execute_strict_scnf() {
    let mut plan = compile(
        r#"component App
  state opt = none
  state out = ""
  action setSome
    opt = some("hi")
  action setNone
    opt = none
  action runUnwrap
    out = ""
  action runDiscard
    out = ""
  view
    column
      button "Some" testId="some" press=setSome
      button "None" testId="none" press=setNone
      button "Unwrap" testId="unwrap" press=runUnwrap
      button "Discard" testId="discard" press=runDiscard
      text out
"#,
    );

    let opt_slot = slot_id(&plan, "opt");
    let out_slot = slot_id(&plan, "out");
    let prefix = intern(&mut plan, "got:");
    let empty_lbl = intern(&mut plan, "empty");
    let yes_lbl = intern(&mut plan, "present");
    let no_lbl = intern(&mut plan, "absent");

    // IfSomeUnwrap with BindLocal .. DropLocal:
    //   out = if let Some(s) = opt { "got:" + s } else { "empty" }
    let mut unwrap_asm = Asm::new();
    let none_u = unwrap_asm.label();
    let join_u = unwrap_asm.label();
    unwrap_asm
        .load_slot(opt_slot)
        .jump_if_none(none_u)
        .simple(Opcode::Unwrap)
        .bind_local()
        .str(prefix)
        .load_local(0)
        .simple(Opcode::Concat)
        .drop_local()
        .jump(join_u)
        .place(none_u)
        .simple(Opcode::Pop)
        .str(empty_lbl)
        .place(join_u)
        .store_slot(out_slot);
    let unwrap_code = append_code(&mut plan, unwrap_asm);
    let idx_unwrap = action_idx(&plan, "runUnwrap");
    plan.actions[idx_unwrap].body = unwrap_code;

    // IfSomeDiscard:
    //   out = if opt is Some(_) { "present" } else { "absent" }
    let mut discard_asm = Asm::new();
    let none_d = discard_asm.label();
    let join_d = discard_asm.label();
    discard_asm
        .load_slot(opt_slot)
        .jump_if_none(none_d)
        .simple(Opcode::Pop)
        .str(yes_lbl)
        .jump(join_d)
        .place(none_d)
        .simple(Opcode::Pop)
        .str(no_lbl)
        .place(join_d)
        .store_slot(out_slot);
    let discard_code = append_code(&mut plan, discard_asm);
    let idx_discard = action_idx(&plan, "runDiscard");
    plan.actions[idx_discard].body = discard_code;

    let plan = Plan::decode(&plan.encode()).expect("Format-7 round-trip");
    VerifiedPlan::verify(plan.clone(), VerifyMode::Strict)
        .expect("IfSomeUnwrap/IfSomeDiscard must pass strict SCNF");

    let mut engine = CoreEngine::new(&plan, 1, host()).unwrap();
    assert_eq!(engine.open("/").unwrap(), "/");
    let btn_some = find_node(&mut engine, "some");
    let btn_none = find_node(&mut engine, "none");
    let btn_unwrap = find_node(&mut engine, "unwrap");
    let btn_discard = find_node(&mut engine, "discard");

    let press = |engine: &mut CoreEngine, node: u32| {
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
    };

    press(&mut engine, btn_unwrap);
    assert_eq!(engine.slot_by_name("out"), Some(&Value::str("empty")));
    press(&mut engine, btn_discard);
    assert_eq!(engine.slot_by_name("out"), Some(&Value::str("absent")));

    press(&mut engine, btn_some);
    press(&mut engine, btn_unwrap);
    assert_eq!(engine.slot_by_name("out"), Some(&Value::str("got:hi")));
    press(&mut engine, btn_discard);
    assert_eq!(engine.slot_by_name("out"), Some(&Value::str("present")));

    press(&mut engine, btn_none);
    press(&mut engine, btn_unwrap);
    assert_eq!(engine.slot_by_name("out"), Some(&Value::str("empty")));
}
