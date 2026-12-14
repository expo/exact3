#[test]
fn seeded_keyed_resource_hooks_require_exactly_one_anchor() {
    let plan = contract::compile(include_str!(
        "../../apps/web-fixture/src3-items/app.contract"
    ))
    .unwrap();
    let plan = crate::plan::Plan::new(&plan);
    let runtime = crate::mutation::plan_transaction(&plan);
    let wire = |runtime| super::wire(&plan, runtime, &Default::default(), false, false);
    let wired = wire(runtime.clone()).unwrap();
    assert!(wired.contains("familyRows(resources[row?.family])"));
    assert!(!wired.contains("mutation.due=sample()"));
    assert!(!wired.contains("scan("));
    for anchor in [
        "function gates(){",
        super::GATES_END,
        "!wanted.includes(entry)",
        "turn(apply({failure:['error',turn.error.message,'']}))",
    ] {
        for replacement in [String::new(), anchor.repeat(2)] {
            assert!(wire(runtime.replace(anchor, &replacement)).is_err());
        }
    }
}
#[test]
fn seeded_source_runtime_hooks_refuse_missing_text() {
    let plan =
        contract::compile(include_str!("../../apps/web-fixture/sources/app.contract")).unwrap();
    let plan = crate::plan::Plan::new(&plan);
    let runtime = crate::mutation::full_transaction();
    let wire = |runtime| super::wire(&plan, runtime, &Default::default(), false, false);
    assert!(wire(runtime.clone()).is_ok());
    for hook in [
        "release();scan(true);verdict='Accepted';",
        "forced.clear();scan(false);verdict=",
        "}schedule();return verdict;",
        "turn(apply({failure:['error',turn.error.message,'']}))",
        "function scalar(",
        "function snapshot(",
    ] {
        assert!(runtime.contains(hook));
        assert!(wire(runtime.replace(hook, "missing")).is_err(), "{hook}");
    }
}
