//! Execute the format-6 fixture with its emitted evaluator links.
use exact_plan::{ActionsId, Plan};
fn main() {
    let path = std::env::args_os()
        .nth(1)
        .expect("supply the compiled state plan");
    let p = Plan::decode(&std::fs::read(path).unwrap()).unwrap();
    let mut session = exact_core_plan::boot_selected(
        &p,
        1,
        Default::default(),
        "/",
        0.,
        include!("../tests/fixtures/body.expr"),
    )
    .unwrap();
    session.action(ActionsId(0), &[]).unwrap();
    assert_eq!(session.reader().node_at(0).unwrap().text, "3");
}
