//! A declared fetch whose request sends a literal `Authorization` header answers for one
//! account: its `keep` keeps nothing, and an entry an earlier build kept for it, under the key
//! of the very request this launch sends, is forgotten from the host's image and never seeds
//! an offline relaunch. The public resource beside it is kept and seeded as before.
use super::*;
use crate::{Answer, DataError, FailureKind, Outcome, Response, RunnerLinks, Store};
use exact_kernel::Kernel;

const SOURCE: &str = r##"shape Note
  id: number
  title: string

source mine() as shape Note[]
  url "https://notes.example/mine"
  header "Authorization" "Bearer test"

source everyone() as shape Note[]
  url "https://notes.example/everyone"

component App
  resource list = mine() as shape Note[] else empty() keep
  resource shared = everyone() as shape Note[] else empty() keep
  derive titles = list.map((n) => n.title).join(",")
  derive public = shared.map((n) => n.title).join(",")
  view
    text titles + public
"##;

/// A data module whose sources are all declared, holding the host's kept image until the boot
/// takes it.
struct Module(Vec<(String, Vec<u8>)>);

impl DataSource for Module {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(source.into()))
    }
    fn answer(&mut self, _: &mut Store, source: &str, _: &[Value]) -> Result<Answer, DataError> {
        Err(DataError::UnknownSource(source.into()))
    }
}

fn boot(image: Vec<(String, Vec<u8>)>) -> Runner<Module> {
    let selection = crate::RunnerSelection::from(RunnerLinks::ALL).with_kept_entry(Some(
        KeptEntry::linked(|m: &mut Module| std::mem::take(&mut m.0), |_, _| false),
    ));
    Runner::boot_fresh_with_delivery_linked(
        selection,
        Plan::decode(&contract::compile(SOURCE).unwrap().encode()).unwrap(),
        Module(image),
        Kernel::with_monospace(),
        Vec::new(),
        Default::default(),
        Default::default(),
        "/",
    )
    .unwrap()
}

fn notes(title: &str) -> Value {
    Value::list(vec![Value::record(vec![
        Value::Number(1.),
        Value::str(title),
    ])])
}

/// Land `outcome` for `target`'s request, which must be out.
fn land(r: &mut Runner<Module>, target: &str, outcome: Outcome) {
    r.take_requests();
    let ticket = (r.in_flight().iter())
        .find(|(name, _)| name == target)
        .unwrap_or_else(|| panic!("no request for {target}"))
        .1;
    r.fulfill(ticket, outcome).unwrap();
}

fn reply(title: &str) -> Outcome {
    Outcome::Response(Response {
        status: 200,
        headers: vec![("content-type".into(), "application/json".into())],
        body: format!(r#"[{{"id":1,"title":"{title}"}}]"#).into_bytes(),
    })
}

/// The kept image a host takes from `r`.
fn image(r: &Runner<Module>) -> Vec<(String, Vec<u8>)> {
    (r.kept_entries())
        .map(|(name, bytes)| (name.to_string(), bytes.to_vec()))
        .collect()
}

/// What the runner shows (`titles`, `public`) and the kept entries it holds, by name.
fn shown(r: &Runner<Module>) -> (Value, Value, Vec<String>) {
    (
        r.derive("titles").cloned().unwrap(),
        r.derive("public").cloned().unwrap(),
        r.kept_entries().map(|(name, _)| name.to_string()).collect(),
    )
}

#[test]
fn a_credentialed_declared_answer_is_never_kept_nor_seeded_at_an_offline_relaunch() {
    let plan = contract::compile(SOURCE).unwrap();
    let scoped: Vec<_> = (plan.resource_sources().iter())
        .map(|source| source.account_scoped())
        .collect();
    assert_eq!(scoped, [true, false]);
    // What a build that kept the account's answer left: each entry under the key of the request
    // this launch sends, so only the classification can refuse the account's.
    let stale = |name: &str, i: usize, title: &str| {
        let key = request_key(&plan, i, &[]).unwrap();
        (
            kept_name(name),
            super::super::kept::encode(&[key], &notes(title)),
        )
    };
    let earlier = vec![
        stale("list", 0, "Account A's note"),
        stale("shared", 1, "Shared"),
    ];
    let (list, shared) = (kept_name("list"), kept_name("shared"));

    let mut r = boot(earlier);
    assert_eq!(
        shown(&r),
        (Value::str(""), Value::str("Shared"), vec![shared.clone()]),
        "the account's entry seeds nothing; the public one does"
    );
    assert!(
        r.take_kept_writes(),
        "the account's entry leaves the host's image"
    );
    // Offline: both requests fail, and nothing is shown, kept or forgotten.
    for target in ["list", "shared"] {
        let offline = Outcome::Failed {
            kind: FailureKind::Network,
            message: "offline".into(),
        };
        land(&mut r, target, offline);
    }
    assert_eq!(
        shown(&r),
        (Value::str(""), Value::str("Shared"), vec![shared.clone()])
    );
    assert!(!r.take_kept_writes());
    // The next launch, online with account B signed in: both answer, and only the public
    // answer is kept.
    let mut r = boot(image(&r));
    land(&mut r, "list", reply("Account B's note"));
    land(&mut r, "shared", reply("Shared again"));
    assert_eq!(
        shown(&r),
        (
            Value::str("Account B's note"),
            Value::str("Shared again"),
            vec![shared.clone()]
        )
    );
    assert!(r.take_kept_writes());
    assert!(!image(&r).iter().any(|(name, _)| *name == list));
    // The next offline relaunch shows the public answer the last one kept, and no account's.
    let r = boot(image(&r));
    assert_eq!(
        shown(&r),
        (Value::str(""), Value::str("Shared again"), vec![shared])
    );
}
