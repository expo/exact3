mod control;

use exact_sync_conformance::check::{self, hold, run_history, Checked, Held, Stopped, Wire};
use exact_sync_conformance::history::{Call, MOST_STATES, REQUEST_FIELDS};
use exact_sync_conformance::wire::{self, Limits};
use exact_sync_conformance::{count, coverage, difference_group, m_limits, report, wire_for};
use exact_sync_reference as reference;
use serde_json::{json, Value};
use std::{cell::RefCell, collections::BTreeMap, path::Path, process::Command, rc::Rc};

wire_for!(control);

fn two(incarnation: u64, limits: Limits, position: u64) -> Vec<Box<dyn check::Checked>> {
    vec![
        Box::new(Held::<reference::Server>::start(
            "reference",
            incarnation,
            limits,
            position,
        )),
        Box::new(Held::<control::Server>::start(
            "control",
            incarnation,
            limits,
            position,
        )),
    ]
}

#[test]
fn generator_is_deterministic() {
    let a = run_history(two, 11, Limits::SEARCH, 60);
    let b = run_history(two, 11, Limits::SEARCH, 60);
    assert_eq!(a.calls, b.calls);
}

#[test]
fn generator_accepts_maximum_run_limit() {
    let limits = Limits {
        run: u16::MAX,
        ..Limits::APART
    };
    let history = run_history(check::one::<reference::Server>, 271, limits, 2);
    assert_eq!(history.calls.len(), 2);
    assert_eq!(history.differ_at, None);
}

#[test]
fn hold_accepts_maximum_seed_at_end_of_budget() {
    let limits = Limits::APART;
    let passed = check::hold_at::<reference::Server>(&[limits], u64::MAX, 1).unwrap();
    assert_eq!(passed.calls, [(limits, 1)]);
    assert_eq!(passed.histories, 1);
}

#[test]
fn generator_sends_every_kind_of_call() {
    let mut kinds = [0usize; 7];
    let mut refusals = std::collections::BTreeSet::new();
    let mut response_kinds = std::collections::BTreeSet::new();
    let mut other_exhausted = 0;
    for seed in 0..60 {
        let h = run_history(two, seed, Limits::SEARCH, 150);
        let mut held =
            Held::<reference::Server>::start("reference", h.incarnation, Limits::SEARCH, h.start);
        for c in &h.calls {
            kinds[match c {
                Call::Register(_) => 0,
                Call::Request(_) => 1,
                Call::Other(_) => 2,
                Call::Restart => 3,
                Call::Start { .. } => 4,
                Call::StopRequest(..) => 5,
                Call::StopOther(..) => 6,
            }] += 1;
            let r = held.call(c).expect("reference conforms");
            match (c, r.first()) {
                (Call::Request(_), Some(3)) => {
                    refusals.insert(r[1]);
                }
                (Call::Request(_), Some(2)) => {
                    response_kinds.insert(r[1]);
                }
                (Call::Other(_), _) if r == [2, 5] => other_exhausted += 1,
                _ => {}
            }
        }
    }
    assert!(kinds.iter().all(|&k| k > 0), "{kinds:?}");
    // every reason a request can be refused with, exhausted too, and every response kind
    assert!(
        [1, 2, 3, 4, 5].iter().all(|r| refusals.contains(r)),
        "{refusals:?}"
    );
    assert_eq!(response_kinds.len(), 5, "{response_kinds:?}");
    assert!(other_exhausted > 0);
}

/// The reference and control, the same calls, at the three conformance limits values.
#[test]
fn two_servers_small_count() {
    for limits in Limits::CONFORMANCE {
        let c = count(two, 1, 150, limits, 150, 1);
        println!("{}", report(two, &c));
        assert_eq!(c.histories, 150);
        assert_eq!(c.calls, 150 * 150);
        assert_eq!(c.differing, 0, "{}", report(two, &c));
    }
}

fn show(id: [u8; 16], incarnation: u64, frontier: u64, chain: [u8; 32]) -> Vec<u8> {
    wire::Request {
        incarnation,
        installation: id,
        base: 0,
        acknowledged: 0,
        first: frontier + 1,
        chain,
        ops: Vec::new(),
    }
    .encode()
}

/// The control always makes a stopped request. The reference makes it for an odd choice.
/// A following request distinguishes the two states (LLP 1203.000 §5.6).
#[test]
fn stopped_call_each_choice_is_taken() {
    let id = [7; 16];
    let inc = 5;
    let c0 = wire::chain0(&id, inc);
    let op = wire::op(wire::ADD, b"k", Some(b"t"));
    let c1 = wire::chain_next(&c0, &op);
    let run = wire::Request {
        incarnation: inc,
        installation: id,
        base: 0,
        acknowledged: 0,
        first: 1,
        chain: c1,
        ops: vec![op],
    }
    .encode();
    for (choice, made_m) in [(1, true), (2, false)] {
        let calls = [Call::Register(id), Call::StopRequest(run.clone(), choice)];
        let mut servers = two(inc, Limits::SEARCH, 0);
        for c in &calls {
            for s in servers.iter_mut() {
                s.call(c).unwrap();
            }
        }
        assert!(servers.iter().all(|s| s.held() == 2));
        // The installation from base 0, with the chain each state ends at: one of the two is a
        // mismatch or a gap in one state and a response in the other.
        for (k, s) in servers.iter_mut().enumerate() {
            let made = [made_m, true][k];
            let probe = if made {
                show(id, inc, 1, c1)
            } else {
                show(id, inc, 0, c0)
            };
            let r = s
                .call(&Call::Request(probe))
                .unwrap_or_else(|_| panic!("{} conforms", s.name()));
            assert_eq!(r[1], 0, "{}: changes", s.name());
            assert_eq!(s.held(), 1, "{}: told apart", s.name());
        }
    }
}

/// A server that makes a stopped call and one change more: its reply equals neither state's.
struct MoreThanWhole(reference::Server);

impl Wire for MoreThanWhole {
    fn start(incarnation: u64, limits: Limits, position: u64) -> Self {
        MoreThanWhole(reference::Server::start(
            incarnation,
            m_limits(limits),
            position,
        ))
    }
    fn register(&mut self, installation: [u8; 16]) {
        self.0.register(installation)
    }
    fn request(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.0.request(bytes)
    }
    fn other(&mut self, operation: &[u8]) -> Vec<u8> {
        self.0.other(operation)
    }
    fn restart(&mut self) {}
    fn stopped(&mut self, call: Stopped<'_>, _choice: u64) {
        match call {
            Stopped::Request(b) => {
                self.0.request(b);
            }
            Stopped::Other(b) => {
                self.0.other(b);
            }
        }
        self.0.other(&wire::op(wire::ADD, b"zz-more", Some(b"t")));
    }
}

#[test]
fn a_reply_equal_to_neither_state_does_not_conform() {
    let f = hold::<MoreThanWhole>(1, 20_000).expect_err("refused");
    println!("{}\n{}", f.field, f.decoded);
    assert!(f
        .shortened
        .iter()
        .any(|c| matches!(c, Call::StopRequest(..) | Call::StopOther(..))));
}

/// A server whose start stops near the end of the numbers.
struct StartStopsNearTheEnd(reference::Server);

impl Wire for StartStopsNearTheEnd {
    fn start(incarnation: u64, limits: Limits, position: u64) -> Self {
        assert!(position < u64::MAX - 1000, "no start so near the end");
        StartStopsNearTheEnd(reference::Server::start(
            incarnation,
            m_limits(limits),
            position,
        ))
    }
    fn register(&mut self, installation: [u8; 16]) {
        self.0.register(installation)
    }
    fn request(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.0.request(bytes)
    }
    fn other(&mut self, operation: &[u8]) -> Vec<u8> {
        self.0.other(operation)
    }
    fn restart(&mut self) {
        self.0.restart()
    }
    fn stopped(&mut self, call: Stopped<'_>, choice: u64) {
        match call {
            Stopped::Request(b) => self.0.stopped_request(b, choice),
            Stopped::Other(b) => self.0.stopped_other(b, choice),
        }
    }
}

/// A panic in the first start is a failure the check reports, and does not stop the caller.
#[test]
fn a_start_that_panics_is_refused() {
    let f = hold::<StartStopsNearTheEnd>(1, 200_000).expect_err("refused");
    let near = |p: u64| p >= u64::MAX - 1000;
    let started_near = near(f.start)
        || f.shortened
            .iter()
            .any(|c| matches!(c, Call::Start { position, .. } if near(*position)));
    assert!(started_near && f.shortened.len() <= 3, "{}", f.decoded);
    println!("{}\n{}", f.field, f.decoded);
    let mut first = Held::<StartStopsNearTheEnd>::start("tested", 1, Limits::APART, u64::MAX);
    assert!(check::Checked::call(&mut first, &Call::Restart).is_err());
}

/// The bound on carried states holds, and is reached past four.
#[test]
fn carried_states_stay_within_the_bound() {
    let mut most = 0;
    let mut past_four = 0;
    for seed in 1..1000 {
        let h = run_history(two, seed, Limits::APART, 200);
        assert!(h.differ_at.is_none());
        assert!(h.most_held <= MOST_STATES, "seed {seed}: {}", h.most_held);
        most = most.max(h.most_held);
        past_four += usize::from(h.most_held > 4);
        if past_four >= 3 && seed >= 200 {
            break;
        }
    }
    assert!(past_four >= 3, "{most}");
}

#[test]
fn control_conforms() {
    for limits in Limits::CONFORMANCE {
        let boundaries = Rc::new(RefCell::new(control::Boundaries::default()));
        let mut calls = [0; 7];
        let mut moved = [0; 10];
        let p = check::hold_using(
            &[limits],
            1,
            20_000,
            |source, incarnation, limits, position| {
                let start = {
                    let boundaries = matches!(source, check::HistorySource::Generated(_))
                        .then(|| Rc::clone(&boundaries));
                    move |i, l, p| {
                        let server = <control::Server as Wire>::start(i, l, p);
                        match &boundaries {
                            Some(b) => server.observing(Rc::clone(b)),
                            None => server,
                        }
                    }
                };
                vec![Box::new(Held::with_start(
                    "control",
                    incarnation,
                    limits,
                    position,
                    start,
                ))]
            },
            |history| {
                for call in &history.calls {
                    let kind = match call {
                        Call::Start { .. } => 0,
                        Call::Register(_) => 1,
                        Call::Request(_) => 2,
                        Call::Other(_) => 3,
                        Call::Restart => 4,
                        Call::StopRequest(..) => 5,
                        Call::StopOther(..) => 6,
                    };
                    calls[kind] += 1;
                }
                for (total, count) in moved.iter_mut().zip(history.moved) {
                    *total += count;
                }
            },
        )
        .map_err(|f| f.decoded)
        .unwrap();
        assert_eq!(p.calls, [(limits, 20_000)]);
        assert!(p.stopped_calls > 0);
        assert_eq!(calls.iter().sum::<usize>(), 20_000);
        let b = boundaries.borrow();
        println!("{limits:?}: {b:?}, calls {calls:?}, fields changed {moved:?}");
        assert_default_coverage(
            limits,
            [
                ("RUN", b.run.at, b.run.past),
                ("KEPT", b.kept.at, b.kept.past),
                ("ROWS", b.rows.at, b.rows.past),
                ("GONE", b.gone.at, b.gone.past),
            ],
            b.owed_over,
            calls,
            moved,
        );
    }
}

fn assert_default_coverage(
    limits: Limits,
    boundaries: [(&str, usize, usize); 4],
    owed_over: usize,
    calls: [usize; 7],
    moved: [u64; 10],
) {
    for (name, at, one_past) in boundaries {
        assert!(
            at > 0 && one_past > 0,
            "{limits:?}: {name} at {at}, one past {one_past}"
        );
    }
    assert!(
        owed_over > 0,
        "{limits:?}: no request owed more than ROWS images"
    );
    for (name, count) in [
        "start",
        "register",
        "request",
        "other",
        "restart",
        "stopped request",
        "stopped other",
    ]
    .into_iter()
    .zip(calls)
    {
        assert!(count > 0, "{limits:?}: no {name} call");
    }
    for (name, count) in REQUEST_FIELDS.into_iter().zip(moved) {
        assert!(count > 0, "{limits:?}: no request changed {name}");
    }
}

#[test]
#[ignore = "reports the coverage of 240,000 generated calls and a replay"]
fn print_coverage() {
    for limits in Limits::CONFORMANCE {
        for (k, v) in coverage(two, 1, 200, limits, 400) {
            println!(
                "{:?} {k}: {v}",
                (limits.run, limits.kept, limits.rows, limits.gone)
            );
        }
    }
}

/// Prints one history (`SYNC_CHECK_SEED`, `SYNC_CHECK_LEN`, `SYNC_CHECK_LIMITS=run,kept,rows,gone`), decoded.
#[test]
#[ignore]
fn print_history() {
    let seed = std::env::var("SYNC_CHECK_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let len = std::env::var("SYNC_CHECK_LEN")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(40);
    let limits = limits_from_env().unwrap_or(Limits::V1);
    let h = run_history(two, seed, limits, len);
    println!(
        "{}",
        check::describe(two, h.incarnation, limits, h.start, &h.calls)
    );
}

fn limits_from_env() -> Option<Limits> {
    let v = std::env::var("SYNC_CHECK_LIMITS").ok()?;
    let n: Vec<u16> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
    match n[..] {
        [run, kept, rows, gone] => Some(Limits {
            run,
            kept,
            rows,
            gone,
        }),
        _ => None,
    }
}

/// The longer count at all three limits values.
#[test]
#[ignore]
fn first_count_long() {
    let n: u64 = std::env::var("SYNC_CHECK_HISTORIES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(2000);
    let len: usize = std::env::var("SYNC_CHECK_LEN")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(300);
    for limits in Limits::CONFORMANCE {
        let c = count(two, 1, n, limits, len, 3);
        println!("{}", report(two, &c));
    }
}

/// The control at the long-run budget, from seeds 1 and 1,001.
#[test]
#[ignore]
fn control_at_the_default_budget() {
    for seed in [1, 1001] {
        let p = hold::<control::Server>(seed, check::DEFAULT_BUDGET)
            .map_err(|f| f.decoded)
            .unwrap();
        println!("control from seed {seed}: {p:?}");
    }
}

/// At the end of the numbers (LLP 1203.000 §5.5 row 7, LLP 1203.000 §5.6): the reference and control started at 2^64 − 2 take one
/// change, refuse the next at the other door (`2, 5`, the removal of a live row included) and
/// refuse a request with a new number as exhausted. They take an empty request.
#[test]
#[ignore]
fn the_end_of_the_numbers() {
    let id = [3; 16];
    let inc = 9;
    let c0 = wire::chain0(&id, inc);
    let op = wire::op(wire::ADD, b"j", Some(b"t"));
    let c1 = wire::chain_next(&c0, &op);
    let one = wire::Request {
        incarnation: inc,
        installation: id,
        base: 0,
        acknowledged: 0,
        first: 1,
        chain: c1,
        ops: vec![op],
    }
    .encode();
    let expect: [(Call, Vec<u8>); 6] = [
        (Call::Register(id), vec![]),
        (Call::Other(wire::op(wire::ADD, b"k", Some(b"t"))), vec![1]),
        (Call::Other(wire::op(wire::REMOVE, b"k", None)), vec![2, 5]),
        (
            Call::Other(wire::op(wire::REMOVE, b"absent", None)),
            vec![0],
        ),
        (
            Call::Other(wire::op(wire::REPLACE, b"absent", Some(b"t"))),
            vec![2, 2],
        ),
        (Call::Request(one), vec![3, 5]),
    ];
    let mut servers = two(inc, Limits::APART, u64::MAX - 1);
    for (call, want) in &expect {
        for s in servers.iter_mut() {
            assert_eq!(&s.call(call).unwrap(), want, "{} at {call:?}", s.name());
        }
    }
    for s in servers.iter_mut() {
        let r = s.call(&Call::Request(show(id, inc, 0, c0))).unwrap();
        let (_, Ok(wire::Reply::Response(resp))) = wire::read_reply(&r, Limits::APART) else {
            panic!()
        };
        assert_eq!(resp.position, u64::MAX);
        assert_eq!(resp.images.len(), 1, "{}: the row stays", s.name());
    }
}

/// The comparison names a changed version whose reply is outside the carried states.
#[test]
fn a_difference_names_the_changed_version() {
    fn pair(incarnation: u64, limits: Limits, position: u64) -> Vec<Box<dyn check::Checked>> {
        vec![
            Box::new(Held::<reference::Server>::start(
                "reference",
                incarnation,
                limits,
                position,
            )),
            Box::new(Held::<MoreThanWhole>::start(
                "changed",
                incarnation,
                limits,
                position,
            )),
        ]
    }
    let h = (1..200)
        .map(|seed| run_history(pair, seed, Limits::SEARCH, 400))
        .find(|h| h.differ_at.is_some())
        .expect("a miss");
    assert_eq!(h.missed, ["changed"]);
    let g = difference_group(pair, &h);
    assert!(g.starts_with("changed: "), "{g}");
}

#[test]
fn sync_packages_have_no_incoming_workspace_dependencies() {
    let output = Command::new(env!("CARGO"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "metadata",
            "--all-features",
            "--offline",
            "--locked",
            "--format-version",
            "1",
        ])
        .output()
        .expect("run Cargo metadata");
    assert!(
        output.status.success(),
        "Cargo metadata failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: Value = serde_json::from_slice(&output.stdout).expect("parse Cargo metadata");
    let edges = incoming_sync_dependencies(&metadata);
    assert!(
        edges.is_empty(),
        "remove dependencies into sync/: {}",
        edges.join(", ")
    );

    let root = Path::new(metadata["workspace_root"].as_str().unwrap());
    let seeded = json!({
        "workspace_root": root,
        "workspace_members": ["example", "reference", "conformance"],
        "packages": [
            {"id": "example", "name": "example", "manifest_path": root.join("example/Cargo.toml")},
            {"id": "reference", "name": "exact-sync-reference", "manifest_path": root.join("sync/reference/Cargo.toml")},
            {"id": "conformance", "name": "exact-sync-conformance", "manifest_path": root.join("sync/conformance/Cargo.toml")}
        ],
        "resolve": {"nodes": [
            {"id": "example", "deps": [
                {"pkg": "reference", "dep_kinds": [{"kind": null}, {"kind": "dev"}, {"kind": "build"}]}
            ]},
            {"id": "conformance", "deps": [
                {"pkg": "reference", "dep_kinds": [{"kind": null}]}
            ]}
        ]}
    });
    assert_eq!(
        incoming_sync_dependencies(&seeded),
        [
            "example -> exact-sync-reference (normal)",
            "example -> exact-sync-reference (dev)",
            "example -> exact-sync-reference (build)",
        ]
    );
}

fn incoming_sync_dependencies(metadata: &Value) -> Vec<String> {
    let sync = Path::new(metadata["workspace_root"].as_str().unwrap()).join("sync");
    let mut sync_packages = BTreeMap::new();
    let mut workspace_packages = BTreeMap::new();
    let members = metadata["workspace_members"].as_array().unwrap();
    for package in metadata["packages"].as_array().unwrap() {
        let id = package["id"].as_str().unwrap();
        let name = package["name"].as_str().unwrap();
        if Path::new(package["manifest_path"].as_str().unwrap()).starts_with(&sync) {
            sync_packages.insert(id, name);
        } else if members.contains(&package["id"]) {
            workspace_packages.insert(id, name);
        }
    }
    let mut edges = Vec::new();
    // Resolved package IDs also cover aliases and packages selected by a Cargo patch.
    for node in metadata["resolve"]["nodes"].as_array().unwrap() {
        let Some(source) = workspace_packages.get(node["id"].as_str().unwrap()) else {
            continue;
        };
        for dependency in node["deps"].as_array().unwrap() {
            let Some(target) = sync_packages.get(dependency["pkg"].as_str().unwrap()) else {
                continue;
            };
            for kind in dependency["dep_kinds"].as_array().unwrap() {
                let kind = kind["kind"].as_str().unwrap_or("normal");
                edges.push(format!("{source} -> {target} ({kind})"));
            }
        }
    }
    edges
}
