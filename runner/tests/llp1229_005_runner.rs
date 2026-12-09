//! LLP 1229.005 Slice D W1 gate test for `persist_keys` (`D3.3`) in `exact-runner`.

use exact_kernel::{Kernel, NodeType};
use exact_plan::{asm::Asm, builder::PlanBuilder, EventKind, Plan, TypeKind, Value};
use exact_runner::{DataError, DataSource, Event, Runner};

#[derive(Default)]
struct NoData;

impl DataSource for NoData {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        panic!("unexpected query: {source}")
    }
    fn ready(&self) -> bool {
        true
    }
}

fn plan_with_persist(
    var_name: &str,
    persist_key: Option<&str>,
    init: Value,
    kind: TypeKind,
) -> Plan {
    let mut b = PlanBuilder::new(exact_kernel::SCHEMA_DIGEST, 1);
    let ty = b.primitive(kind);
    let mut init_asm = Asm::new();
    match &init {
        Value::Int(n) => {
            init_asm.int(*n);
        }
        Value::Number(n) => {
            init_asm.number(*n);
        }
        _ => unreachable!(),
    }
    let init_code = b.code(init_asm);
    let slot = b.slot(var_name, ty, init_code);
    b.set_slot_persist(slot, true);
    if let Some(k) = persist_key {
        b.persist_key(slot, k);
    }
    let mut set_asm = Asm::new();
    match kind {
        TypeKind::Int => {
            set_asm.int(42);
        }
        TypeKind::Number => {
            set_asm.number(42.0);
        }
        _ => unreachable!(),
    }
    set_asm.store_slot(slot);
    let set_code = b.code(set_asm);
    let act = b.action("set", &[], &[slot], set_code);
    let handlers = [(EventKind::Press, act, &[][..])];
    b.node(NodeType::View as u8, None, None, 0, &[], &handlers, None);
    b.finish().unwrap()
}

#[test]
fn llp1229_005_s3_persist_keys_survive_variable_rename_and_legacy_fallback() {
    // 1. Slate `persist x key="app.counter": int = 0` writes under `exact.state.app.counter`
    //    and restores cleanly after renaming `x` -> `renamed_counter` with the same `key`.
    let plan_v1 = plan_with_persist("x", Some("app.counter"), Value::Int(0), TypeKind::Int);
    let mut r1 = Runner::boot_stored(
        plan_v1,
        NoData,
        Kernel::with_monospace(),
        vec![],
        Default::default(),
        "/",
    )
    .unwrap();
    let root = r1.roots()[0];
    r1.dispatch(root, Event::Press).unwrap();
    assert_eq!(r1.persisted("x"), Some(Value::Int(42)));
    let stored: Vec<(String, Vec<u8>)> = r1
        .take_store_writes()
        .into_iter()
        .filter_map(|w| w.value.map(|v| (w.name, v)))
        .collect();
    assert!(
        stored
            .iter()
            .any(|(k, v)| k == "exact.state.app.counter" && v == b"42"),
        "expected exact.state.app.counter=42 in {stored:?}"
    );
    assert!(
        !stored.iter().any(|(k, _)| k == "exact.state.x"),
        "must not write under variable name when persist_keys declares explicit key"
    );

    let plan_v2 = plan_with_persist(
        "renamed_counter",
        Some("app.counter"),
        Value::Int(0),
        TypeKind::Int,
    );
    let r2 = Runner::boot_stored(
        plan_v2,
        NoData,
        Kernel::with_monospace(),
        stored,
        Default::default(),
        "/",
    )
    .unwrap();
    assert_eq!(r2.slot("renamed_counter"), Some(&Value::Int(42)));
    assert_eq!(r2.persisted("renamed_counter"), Some(Value::Int(42)));

    // 2. Legacy plan without `persist_keys` falls back to `exact.state.<name>`.
    let legacy = plan_with_persist("legacy_count", None, Value::Number(0.0), TypeKind::Number);
    let mut r3 = Runner::boot_stored(
        legacy,
        NoData,
        Kernel::with_monospace(),
        vec![],
        Default::default(),
        "/",
    )
    .unwrap();
    let root3 = r3.roots()[0];
    r3.dispatch(root3, Event::Press).unwrap();
    let legacy_writes: Vec<(String, Vec<u8>)> = r3
        .take_store_writes()
        .into_iter()
        .filter_map(|w| w.value.map(|v| (w.name, v)))
        .collect();
    assert!(
        legacy_writes
            .iter()
            .any(|(k, v)| k == "exact.state.legacy_count" && v == b"42"),
        "legacy persist must keep exact.state.<name>: {legacy_writes:?}"
    );
}
