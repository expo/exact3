//! Refusal acceptance: the declared defects must fail, and every control must hold.
use super::*;
use crate::{instance::RefusalFault, Answer, Outcome as Out, Store};
use crate::{CollectionFeedback, RowMeasurement};
use std::{cell::RefCell, collections::BTreeSet, rc::Rc};
/// No source answers now; `later` answers by a reply whose body is one row's id.
struct NoData;
impl DataSource for NoData {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(source.into()))
    }
    fn answer(&mut self, _: &mut Store, s: &str, a: &[Value]) -> Result<Answer, DataError> {
        match s {
            "later" => Ok(Answer::Later(crate::Request::continuation(1))),
            _ => self.query(s, a).map(Answer::Now),
        }
    }
    fn parse(&mut self, _: &mut Store, _: &str, _: &[Value], o: Out) -> Result<Answer, DataError> {
        let Out::Response(r) = o else { panic!() };
        let id = std::str::from_utf8(&r.body).unwrap().parse().unwrap();
        let row = Value::record(vec![Value::Number(id)]);
        Ok(Answer::Now(Value::list(vec![row])))
    }
}
fn boot(plan: &Plan, full: bool) -> Runner<NoData> {
    let mut r = Runner::boot(
        plan.clone(),
        NoData,
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    r.set_full_evaluation(full);
    r
}
struct Before {
    tree: Vec<u8>,
    ids: String,
    kernel: Vec<u8>,
    slots: String,
    live: Vec<(exact_kernel::NodeKey, ViewId)>,
    protocol: String,
    sides: String,
    aliases: Vec<usize>,
    live_times: String,
    binding_log: Vec<String>,
}
fn before(r: &Runner<NoData>) -> Before {
    let arena = r.kernel.arena();
    let protocol = format!(
        "{:?}/{:?}/{}",
        r.collections(),
        r.kernel.receipts().collect::<Vec<_>>(),
        r.into_view_json(),
    );
    Before {
        tree: r.tree.as_ref().unwrap().refusal_bytes(),
        ids: r.ids.refusal_all(),
        kernel: r.kernel.export(None).unwrap(),
        slots: format!("{:?}", r.slots),
        live: arena
            .iter_live()
            .map(|s| (arena.key(s), arena.local_id(s)))
            .collect(),
        protocol,
        sides: format!(
            "{:?}",
            (
                &r.notes,
                &r.commands,
                &r.surfaces,
                &r.into_view,
                &r.into_view_refused,
                &r.renewed,
                &r.shown,
                r.batch,
                &r.reorder_ops,
                &r.deferred_edges,
                &r.held_edges,
                &r.requests
            )
        ),
        aliases: r.tree.as_ref().unwrap().refusal_aliases(),
        live_times: r.live_times.refusal_bytes(),
        binding_log: r
            .journal()
            .filter(|s| s.contains("; unset"))
            .map(str::to_owned)
            .collect(),
    }
}
fn equivalent(a: &Runner<NoData>, b: &Runner<NoData>) -> bool {
    let snapshot = |r: &Runner<NoData>| {
        let tree = r.tree.as_ref().unwrap();
        (
            r.kernel.export(None).unwrap(),
            tree.refusal_semantics(),
            tree.refusal_aliases(),
            r.ids.refusal_semantics(),
            format!("{:?}", r.slots),
            format!("{:?}", r.collections()),
        )
    };
    snapshot(a) == snapshot(b)
}
fn boot_measured(plan: &Plan, full: bool) -> Runner<NoData> {
    let mut r = boot(plan, full);
    measured_rows(&mut r);
    r
}
fn measured_rows(r: &mut Runner<NoData>) {
    feedback(r, 0.0, None);
}
fn seek(key: u32) -> crate::instance::collection::IntoView {
    crate::instance::collection::IntoView::from_command(&[
        Value::str("feed"),
        Value::Number(key.into()),
    ])
    .unwrap()
}
fn feedback(r: &mut Runner<NoData>, offset: f64, pin: Option<ViewId>) {
    for c in r.collections() {
        let result = r
            .collection_feedback(CollectionFeedback {
                view: c.view,
                revision: c.revision,
                scroll_sequence: c.scroll_sequence + 1,
                offset,
                port_main: 60.0,
                port_cross: 320.0,
                cross: 320.0,
                padding: [0.0; 2],
                measurements: c
                    .rows
                    .iter()
                    .map(|row| RowMeasurement {
                        view: row.view,
                        epoch: row.epoch,
                        size: 20.0,
                    })
                    .collect(),
                focus_view: pin,
                interaction_view: None,
            })
            .unwrap();
        assert!(result.error.is_none(), "feedback: {:?}", result.error);
    }
}
fn check_awaited(failures: &BTreeSet<String>, awaited: &BTreeSet<String>) -> Result<(), String> {
    if failures == awaited {
        return Ok(());
    }
    Err(format!(
        "unlisted failures:\n{}\nlisted but passing:\n{}",
        failures
            .difference(awaited)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n"),
        awaited
            .difference(failures)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    ))
}
fn qualify(failures: BTreeSet<String>, data: &str) {
    if std::env::var_os("EXACT_TXN_DUMP").is_some() {
        for f in &failures {
            eprintln!("AWAITED\t{f}");
        }
    }
    let awaited = data
        .lines()
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
        .map(str::to_owned)
        .collect();
    if std::env::var_os("EXACT_TXN_STRICT").is_some() {
        assert!(
            failures.is_empty(),
            "{} refusal obligations remain",
            failures.len()
        );
    }
    check_awaited(&failures, &awaited).unwrap_or_else(|e| panic!("{e}"));
}
fn record(f: &mut BTreeSet<String>, case: &str, assertion: &str, holds: bool) {
    if !holds {
        f.insert(format!("{case}\t{assertion}"));
    }
}
fn refusal_observations(r: &Runner<NoData>, b: &Before, f: &mut BTreeSet<String>, case: &str) {
    let a = before(r);
    for (name, holds) in [
        ("retained_tree", a.tree == b.tree),
        ("allocator_all_fields", a.ids == b.ids),
        ("root_slots", a.slots == b.slots),
        ("kernel_bytes", a.kernel == b.kernel),
        ("live_membership", a.live == b.live),
        ("protocol_and_receipts", a.protocol == b.protocol),
        ("side_channels", a.sides == b.sides),
        ("slot_aliases", a.aliases == b.aliases),
        ("live_times", a.live_times == b.live_times),
        ("binding_log", a.binding_log == b.binding_log),
    ] {
        record(f, case, name, holds);
    }
}
fn text(r: &Runner<NoData>, id: &str) -> Option<String> {
    r.kernel
        .find_first_by_test_id(id)
        .and_then(|k| r.kernel.node_by_key(k))
        .and_then(|n| n.props.str(exact_kernel::PropId::Text))
        .map(str::to_owned)
}
#[test]
fn helper_awaited_set_refuses_new_failure_and_listed_pass() {
    let one = BTreeSet::from(["case\tassertion".to_owned()]);
    assert!(check_awaited(&one, &one).is_ok());
    assert!(check_awaited(&one, &BTreeSet::new()).is_err());
    assert!(check_awaited(&BTreeSet::new(), &one).is_err());
}
#[test]
fn helper_instrument_is_under_its_ceiling() {
    fn lines(p: &std::path::Path) -> usize {
        std::fs::read_dir(p)
            .unwrap()
            .map(|e| {
                let p = e.unwrap().path();
                if p.is_dir() {
                    lines(&p)
                } else if p.extension().is_some_and(|s| s == "rs") {
                    std::fs::read_to_string(p).unwrap().lines().count()
                } else {
                    0
                }
            })
            .sum()
    }
    let n = lines(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/txn_refusal"));
    assert!(
        n <= 2_145,
        "{n} Rust lines exceeds 2,145; reduce the instrument"
    );
    eprintln!("instrument: {n}/2145 Rust lines");
}
#[path = "completion.rs"]
mod completion;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[path = "cost.rs"]
mod cost;
#[path = "faults.rs"]
mod faults;
#[path = "kinds.rs"]
mod kinds;
#[path = "product.rs"]
mod product;
impl<D: DataSource> Runner<D> {
    pub(crate) fn seed_instance(&mut self, fault: Rc<RefCell<RefusalFault>>) {
        self.refusal_fault = Some(fault);
    }
    pub(super) fn refusal_checkpoint(&self, point: &'static str) -> Result<(), RunnerError> {
        RefusalFault::check(&self.refusal_fault, point).map_err(Into::into)
    }
}
#[path = "state.rs"]
mod state;
