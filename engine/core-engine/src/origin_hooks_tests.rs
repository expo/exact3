use super::*;
use exact_core_eval::CollectionWriteIntent;
use exact_core_plan::{CollectionEditDelivery, CollectionPort};
use exact_plan::{
    asm::Asm,
    collection_v7::{
        collection_schema_digest, pack_collection_status, pack_write_site_status, CollectionFacet,
        CollectionWriteFacet,
    },
    CollectionAccountPolicy, CollectionAuthority, CollectionOrderKind, CollectionPagingKind,
    CollectionWriteVerb, CollectionWritesRow, CollectionsId, CollectionsRow, RegionKind, SlotsId,
    TypeKind, Value,
};
use std::collections::{BTreeMap, VecDeque};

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

/// Attach a first-class Format-7 origin collection, two named `collection_writes` (`site_group` 0 & 1),
/// and wire `save` (Add + StoreSlot + Send) and `overflow` (9 CollectionWrites) into a compiled plan.
fn plan_with_v7_collection() -> (Plan, u16, u16) {
    let mut plan = compile(
        r#"source notify(key: string) as shape string
  url "https://api.example/notify"
component App
  state count = 0
  state lastKey = ""
  state statusSeen = false
  mutation ping as shape string
  action save
    count = count + 1
    lastKey = "placeholder"
    send ping = notify("k")
  action inspect
    statusSeen = true
  action overflow
    count = count + 1
  view
    column
      button "Save" testId="save" press=save
      button "Inspect" testId="inspect" press=inspect
      button "Overflow" testId="overflow" press=overflow
      text `${count}/${lastKey}/${statusSeen}`
"#,
    );

    let intern = |plan: &mut Plan, s: &str| {
        let existing = plan.strings.iter().position(|x| x == s);
        if let Some(i) = existing {
            exact_plan::StrId(i as u32)
        } else {
            let id = exact_plan::StrId(plan.strings.len() as u32);
            plan.strings.push(s.to_owned());
            id
        }
    };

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
    unit_asm.simple(exact_plan::Opcode::Unit);
    let unit_bytes = unit_asm.finish();
    let unit_off = plan.code.len() as u32;
    let mut pool = plan.code.to_vec();
    pool.extend_from_slice(&unit_bytes);
    let unit_code = exact_plan::Code {
        offset: unit_off,
        len: unit_bytes.len() as u32,
    };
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
        pitch: 48.0,
        entities: Default::default(),
        schema_digest: digest,
        served_fetch: None,
        second_key: None,
        field_pointers: Default::default(),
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
        set_fields: Default::default(),
    });
    plan.collection_writes.push(CollectionWritesRow {
        collection: CollectionsId(0),
        site_group: 1,
        verb: CollectionWriteVerb::Remove,
        arg_type: str_ty,
        set_fields: Default::default(),
    });

    let title_str = intern(&mut plan, "Hello");
    let notify_str = intern(&mut plan, "notify");
    let count_slot = SlotsId(
        plan.slots
            .iter()
            .position(|s| plan.str(s.name) == "count")
            .unwrap() as u32,
    );
    let key_slot = SlotsId(
        plan.slots
            .iter()
            .position(|s| plan.str(s.name) == "lastKey")
            .unwrap() as u32,
    );
    let status_slot = SlotsId(
        plan.slots
            .iter()
            .position(|s| plan.str(s.name) == "statusSeen")
            .unwrap() as u32,
    );

    // Action 0 (`save`): Add to collection (returns 32-hex key), store key into `lastKey`,
    // bump `count`, and emit `send ping = notify(drawn_key)`.
    let mut save_asm = Asm::new();
    save_asm
        .str(title_str)
        .record(draft_ty)
        .collection_write(0)
        .bind_local()
        .load_local(0)
        .store_slot(key_slot)
        .load_slot(count_slot)
        .number(1.0)
        .simple(exact_plan::Opcode::Add)
        .store_slot(count_slot)
        .load_local(0)
        .send(exact_plan::MutationsId(0), notify_str, 1)
        .drop_local();
    let save_bytes = save_asm.finish();
    let save_off = pool.len() as u32;
    pool.extend_from_slice(&save_bytes);
    plan.actions[0].body = exact_plan::Code {
        offset: save_off,
        len: save_bytes.len() as u32,
    };

    // Action 1 (`inspect`): read `CollectionStatus` for write-site 0 `Pending`.
    let site0_pending = pack_write_site_status(0, CollectionWriteFacet::Pending).unwrap();
    let col_usable = pack_collection_status(0, CollectionFacet::Usable).unwrap();
    let mut inspect_asm = Asm::new();
    inspect_asm
        .collection_status(site0_pending)
        .store_slot(status_slot);
    let inspect_bytes = inspect_asm.finish();
    let inspect_off = pool.len() as u32;
    pool.extend_from_slice(&inspect_bytes);
    plan.actions[1].body = exact_plan::Code {
        offset: inspect_off,
        len: inspect_bytes.len() as u32,
    };

    // Action 2 (`overflow`): emit nine `Add` collection writes (exceeding the 1..=8 cap).
    let mut overflow_asm = Asm::new();
    for _ in 0..9 {
        overflow_asm
            .str(title_str)
            .record(draft_ty)
            .collection_write(0)
            .simple(exact_plan::Opcode::Pop);
    }
    let overflow_bytes = overflow_asm.finish();
    let overflow_off = pool.len() as u32;
    pool.extend_from_slice(&overflow_bytes);
    plan.actions[2].body = exact_plan::Code {
        offset: overflow_off,
        len: overflow_bytes.len() as u32,
    };

    plan.code = pool.into();
    let decoded = Plan::decode(&plan.encode()).expect("round-trip v7 collection plan");
    exact_plan::verify::VerifiedPlan::verify(
        decoded.clone(),
        exact_plan::verify::VerifyMode::LegacyScnfExempt,
    )
    .expect("v7 collection plan verifies");
    (decoded, site0_pending, col_usable)
}

#[test]
fn collection_write_status_reconcile_and_refused_rollback_on_core_engine() {
    let (plan, site0_pending, _col_usable) = plan_with_v7_collection();
    assert!(exact_core_link::needs_collection_port(&plan));

    struct TestPort {
        next_draw: u8,
        deliveries: VecDeque<CollectionEditDelivery>,
        statuses: BTreeMap<u16, Value>,
        submitted: Vec<(u64, u32, Vec<CollectionWriteIntent>)>,
        draws: Vec<(u64, u16, u16)>,
        rolled_back: Vec<u64>,
        commits: usize,
        refusals: usize,
    }
    impl CollectionPort for TestPort {
        fn next_add_key(&mut self, turn_id: u64, site_group: u16, draw_order: u16) -> [u8; 16] {
            self.draws.push((turn_id, site_group, draw_order));
            self.next_draw += 1;
            [self.next_draw; 16]
        }
        fn rollback_draws(&mut self, turn_id: u64) {
            self.rolled_back.push(turn_id);
        }
        fn status(&self, packed: u16) -> Value {
            self.statuses
                .get(&packed)
                .cloned()
                .unwrap_or(Value::Bool(false))
        }
        fn submit_edit(
            &mut self,
            turn_id: u64,
            collection: u32,
            intents: &[CollectionWriteIntent],
        ) -> CollectionEditDelivery {
            self.submitted.push((turn_id, collection, intents.to_vec()));
            self.deliveries
                .pop_front()
                .unwrap_or(CollectionEditDelivery::Committed)
        }
        fn commit_concluded(&mut self, refused: bool) {
            if refused {
                self.refusals += 1;
            } else {
                self.commits += 1;
            }
        }
    }

    let port = Rc::new(RefCell::new(TestPort {
        next_draw: 0,
        deliveries: VecDeque::from([
            CollectionEditDelivery::Committed,
            CollectionEditDelivery::Refused {
                reason: "disk full".into(),
            },
            CollectionEditDelivery::Reconcile { op: 42 },
            CollectionEditDelivery::Reconcile { op: 43 },
        ]),
        statuses: BTreeMap::from([(site0_pending, Value::Bool(true))]),
        submitted: Vec::new(),
        draws: Vec::new(),
        rolled_back: Vec::new(),
        commits: 0,
        refusals: 0,
    }));

    let mut engine = CoreEngine::new(&plan, 1, host()).unwrap();
    assert_eq!(engine.open("/").unwrap(), "/");
    engine.set_collection_port(Some(port.clone()));

    let find = |engine: &mut CoreEngine, id: &str| {
        let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find { test_id: id.into() })
        else {
            panic!("find {id}");
        };
        node
    };
    let save = find(&mut engine, "save");
    let inspect = find(&mut engine, "inspect");
    let overflow = find(&mut engine, "overflow");

    // 1. Committed: draws deterministic 32-hex key (0x01 repeated 16x), commits slot + releases Send ONCE.
    assert_eq!(engine.post(Event::Press { node: save }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.slot_by_name("count"), Some(&Value::Number(1.0)));
    assert_eq!(
        engine.slot_by_name("lastKey"),
        Some(&Value::str(&"01".repeat(16)))
    );
    let first_work = engine.take_work();
    assert_eq!(first_work.len(), 1, "Committed releases Send once");
    assert_eq!(port.borrow().commits, 1);
    assert_eq!(
        engine.deliver(
            &first_work[0].capability,
            Reply::Response {
                status: 200,
                headers: vec![],
                body: b"\"ok\"".to_vec(),
            },
        ),
        Verdict::Accepted
    );

    // 2. CollectionStatus reads packed write-site facet cleanly.
    assert_eq!(engine.post(Event::Press { node: inspect }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.slot_by_name("statusSeen"), Some(&Value::Bool(true)));

    // 3. Refused: rolls back L1 slot writes, discards Send (0 work), AND rolls back draw cursor!
    assert_eq!(engine.post(Event::Press { node: save }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::CommitRefused);
    assert_eq!(engine.slot_by_name("count"), Some(&Value::Number(1.0)));
    assert!(
        engine.take_work().is_empty(),
        "Refused must discard staged Send"
    );
    assert_eq!(
        port.borrow().rolled_back.len(),
        1,
        "Refused must roll back uncommitted Add draws"
    );

    // 4. Reconcile { op: 42 } -> late Committed:
    //    MUST hold BOTH L1 slots AND staged Send until reconciled (zero early publish or double-send!).
    assert_eq!(engine.post(Event::Press { node: save }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert!(engine.has_pending_reconcile(42));
    assert_eq!(
        engine.slot_by_name("count"),
        Some(&Value::Number(1.0)),
        "Reconcile must hold L1 slot publication"
    );
    assert!(
        engine.take_work().is_empty(),
        "Reconcile must hold staged Send until resolved"
    );
    // Overlapping turn while op 42 awaits reconciliation is blocked BEFORE drawing any keys (`BlockedByReconcile`)!
    assert_eq!(engine.post(Event::Press { node: save }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::CommitRefused);
    assert_eq!(
        port.borrow().rolled_back.len(),
        1,
        "BlockedByReconcile refuses before evaluating the action or drawing keys"
    );
    // Late Applied via runner-minted P14 ReconcileCapability publishes held L1 slot & Send EXACTLY ONCE!
    let cap42 = engine
        .take_reconcile_capability()
        .expect("runner mints one-shot P14 capability for op 42");
    assert_eq!(cap42.op(), 42);
    assert!(
        engine.take_reconcile_capability().is_none(),
        "one-shot capability cannot be minted twice"
    );
    assert_eq!(
        engine.deliver_reconcile(77, cap42, crate::ReconcileVerdict::Applied),
        Verdict::Accepted
    );
    assert!(!engine.has_pending_reconcile(42));
    assert_eq!(engine.slot_by_name("count"), Some(&Value::Number(2.0)));
    assert_eq!(
        engine.slot_by_name("lastKey"),
        Some(&Value::str(&"03".repeat(16)))
    );
    assert_eq!(
        engine.take_work().len(),
        1,
        "late Committed releases held Send exactly once"
    );

    // 5. Reconcile { op: 43 } -> late Unapplied: rolls back draws and discards held slots + Send!
    assert_eq!(engine.post(Event::Press { node: save }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert!(engine.has_pending_reconcile(43));
    let cap43 = engine
        .take_reconcile_capability()
        .expect("runner mints one-shot P14 capability for op 43");
    assert_eq!(cap43.op(), 43);
    assert_eq!(
        engine.deliver_reconcile(
            78,
            cap43,
            crate::ReconcileVerdict::Unapplied {
                reason: "conflict".into(),
            }
        ),
        Verdict::CommitRefused
    );
    assert!(!engine.has_pending_reconcile(43));
    assert_eq!(engine.slot_by_name("count"), Some(&Value::Number(2.0)));
    assert!(
        engine.take_work().is_empty(),
        "late Refused discards held Send"
    );
    assert_eq!(port.borrow().rolled_back.len(), 2);

    // 6. More than 8 collection writes in a single turn traps and rolls back draws cleanly!
    assert_eq!(
        engine.post(Event::Press { node: overflow }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::CommitRefused);
    assert_eq!(
        port.borrow().rolled_back.len(),
        3,
        ">8 writes trap rolls back uncommitted Add draws"
    );

    // 7. Fallback facts on refused apply_origin_writes remain intact.
    let verdict = engine.apply_origin_writes(
        99,
        vec![(SlotsId(0), Value::str("not-a-number"))],
        Vec::new(),
        || vec![(SlotsId(2), Value::Bool(false))],
    );
    assert_eq!(verdict, Verdict::CommitRefused);
    assert_eq!(engine.slot_by_name("statusSeen"), Some(&Value::Bool(false)));
}

#[test]
fn account_mode_caches_exact_account_and_seals_header_tokens() {
    let plan = compile(
        r#"shape Account
  state: string
  subject: string
  error: string
source remote() as shape number
  url "https://api.example/items"
  header "Authorization" "Bearer {secret:auth.access_token}"
component App
  resource account = exactAccount() as shape Account else empty()
  resource items = remote() as shape number else empty()
  action refreshAccount
    refresh account
  view
    column
      button "Refresh" testId="refresh" press=refreshAccount
      text `${account.state}/${items}`
"#,
    );
    let mut engine = CoreEngine::new_with_accounts(&plan, 2, host()).unwrap();
    assert_eq!(engine.open("/").unwrap(), "/");
    let seal = engine.account_seal().expect("account seal").to_owned();
    assert_eq!(seal.len(), 32);

    let http = engine.take_work();
    assert_eq!(http.len(), 1);
    assert_eq!(
        http[0]
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
            .map(|(_, v)| v.as_str()),
        Some(format!("Bearer \u{1}{seal}auth.access_token\u{1}").as_str())
    );

    let calls = engine.take_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].source, "exactAccount");
    let payload = Value::record(vec![
        Value::str("signed-in"),
        Value::str("user-1"),
        Value::str(""),
    ])
    .to_bytes();
    assert!(engine.admits_reply(&calls[0].capability).is_ok());
    let mut saw_admitted = false;
    let delivered = engine
        .deliver_recorded(&calls[0].capability, Reply::Called(Ok(payload)), |_| {
            saw_admitted = true;
        })
        .unwrap();
    assert_eq!(delivered, Verdict::Accepted);
    assert!(saw_admitted);
    assert_eq!(
        engine.admits_reply(&calls[0].capability),
        Err(Verdict::Consumed)
    );

    // Refreshing exactAccount reuses the cached answer synchronously without issuing a new call.
    let Ok(Answered::Node(Some(refresh))) = engine.sync(Question::Find {
        test_id: "refresh".into(),
    }) else {
        panic!("find refresh");
    };
    assert_eq!(engine.post(Event::Press { node: refresh }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert!(engine.take_calls().is_empty());
}

#[test]
fn type_from_host_and_clock_to_work_on_core_engine() {
    let plan = compile(
        r#"component App
  state draft = ""
  state ticks = 0
  action edit(next: string)
    draft = next
  action tick
    ticks = ticks + 1
  task pulse mount
    every(5, tick)
  view
    column
      input value=draft input=edit testId="draft" aria-label="Draft"
      text `${draft}/${ticks}`
"#,
    );
    let mut engine = CoreEngine::new(&plan, 3, host()).unwrap();
    assert_eq!(engine.open("/").unwrap(), "/");
    assert_eq!(
        engine.type_from_host("draft", "hello".into()),
        Ok(Some(false))
    );
    assert_eq!(engine.slot_by_name("draft"), Some(&Value::str("hello")));
    assert_eq!(engine.type_from_host("missing", "x".into()), Ok(None));
    assert_eq!(engine.clock_to(12.), Verdict::Accepted);
    assert_eq!(engine.slot_by_name("ticks"), Some(&Value::Number(2.)));
    assert_eq!(engine.now_ms(), 12.);
}
