//! A kept answer is shown at boot only to the request that would fetch it again (LLP 1162.000
//! D2): an entry kept by one declaration, at one launch's arguments and `with` parameters, under
//! one gate, never seeds another; and a seed no reply replaced is never an answer to a
//! serializer. Each test is one way the rule could fail.
use super::kept_declared::{derive, entries, land, notes, reply, ticket, Module};
use exact_kernel::Kernel;
use exact_plan::Value;
use exact_runner::{Outcome, Runner, RunnerLinks};

fn boot_at(source: &str, url: &str, image: Vec<(String, Vec<u8>)>) -> Runner<Module> {
    Runner::boot_fresh_with_delivery_linked(
        Module::selection(),
        contract::compile(source).unwrap(),
        Module::holding(image),
        Kernel::with_monospace(),
        Vec::new(),
        Default::default(),
        Default::default(),
        url,
    )
    .unwrap()
}

fn requested(r: &mut Runner<Module>, target: &str) -> bool {
    r.take_requests();
    r.in_flight().iter().any(|(name, _)| name == target)
}

const ROUTES: &str = r##"routes nav
  notes "/"
    account "/accounts/:account"

shape Note
  id: number
  title: string
"##;

/// An entry kept at one account's `with` parameter is not shown at another's: the parameter
/// selects the request on the wire, though the call names no identifying argument.
#[test]
fn a_with_parameter_that_selects_the_request_selects_the_entry() {
    let source = format!(
        r##"{ROUTES}
source mine(account: string) as shape Note[]
  url "https://notes.example/accounts/{{account}}/notes"

component App
  resource own = mine() with top(nav).params.account as shape Note[] else empty() keep
  derive titles = own.map((n) => n.title).join(",")
  view
    text titles
"##
    );
    let mut a = boot_at(&source, "/accounts/a", Vec::new());
    land(&mut a, "own", reply(&notes(&["A's note"]), &[]));
    let b = boot_at(&source, "/accounts/b", entries(&a));
    assert_eq!(
        derive(&b, "titles"),
        Value::str(""),
        "not account a's notes"
    );
    let again = boot_at(&source, "/accounts/a", entries(&a));
    assert_eq!(derive(&again, "titles"), Value::str("A's note"));
}

/// An app update that gives the resource's name another declaration shows its placeholder,
/// whatever the two answers' shapes.
#[test]
fn an_entry_kept_by_another_declaration_is_not_shown() {
    let app = |url: &str| {
        format!(
            r##"{ROUTES}
source list() as shape Note[]
  url "{url}"

component App
  resource notes = list() as shape Note[] else empty() keep
  derive titles = notes.map((n) => n.title).join(",")
  view
    text titles
"##
        )
    };
    let v1 = app("https://notes.example/mine");
    let v2 = app("https://notes.example/public");
    let mut a = boot_at(&v1, "/", Vec::new());
    land(&mut a, "notes", reply(&notes(&["Private"]), &[]));
    let b = boot_at(&v2, "/", entries(&a));
    assert_eq!(derive(&b, "titles"), Value::str(""), "version 1's answer");
    let same = boot_at(&v1, "/", entries(&a));
    assert_eq!(derive(&same, "titles"), Value::str("Private"));
}

/// A launch whose gate is closed shows the placeholder: a gated resource is not asked, so no
/// reply would replace a seed, at its own arguments or another launch's.
#[test]
fn a_closed_gate_shows_the_placeholder() {
    let source = format!(
        r##"{ROUTES}
source one(account: string) as shape Note[]
  url "https://notes.example/accounts/{{account}}"

component App
  derive account = top(nav).params.account
  resource detail = one(account) when account != "b" as shape Note[] else empty() keep
  derive titles = detail.map((n) => n.title).join(",")
  view
    text titles
"##
    );
    let mut a = boot_at(&source, "/accounts/a", Vec::new());
    land(&mut a, "detail", reply(&notes(&["A's title"]), &[]));
    let b = boot_at(&source, "/accounts/b", entries(&a));
    assert_eq!(
        derive(&b, "titles"),
        Value::str(""),
        "A's title on B's screen"
    );
}

/// A reply for a member of a `for` resource lands beside a kept root resource.
#[test]
fn a_list_members_reply_lands_beside_a_kept_root_resource() {
    let source = format!(
        r##"{ROUTES}
source all() as shape Note[]
  url "https://notes.example/notes"

source one(id: number) as shape Note
  url "https://notes.example/notes/{{id}}"

component App
  resource list = all() as shape Note[] else empty() keep
  resource members = one(n.id) for n in list key=n.id as shape Note
  view
    text "notes"
"##
    );
    let mut r = boot_at(&source, "/", Vec::new());
    land(&mut r, "list", reply(&notes(&["One"]), &[]));
    r.take_requests();
    let member = (r.in_flight().into_iter())
        .find(|(name, _)| name != "list")
        .expect("a member's request");
    r.fulfill(member.1, reply(r#"{"id":1,"title":"One"}"#, &[]))
        .unwrap();
}

fn failed_refresh() -> Runner<Module> {
    let source = super::kept_declared::SOURCE;
    let mut a = boot_at(source, "/", Vec::new());
    land(&mut a, "list", reply(&notes(&["Milk"]), &[]));
    let mut r = boot_at(source, "/", entries(&a));
    assert_eq!(derive(&r, "titles"), Value::str("Milk"));
    let failed = Outcome::Failed {
        kind: exact_runner::FailureKind::Network,
        message: "offline".into(),
    };
    let t = ticket(&mut r, "list");
    r.fulfill(t, failed).unwrap();
    assert_eq!(derive(&r, "cur"), Value::Bool(false));
    r
}

/// A seed whose refresh failed is not an answer to a page's checkpoint: the restored launch
/// asks again and does not read it as current.
#[test]
fn a_seed_whose_refresh_failed_is_no_answer_to_a_checkpoint() {
    let r = failed_refresh();
    let page = r.document_checkpoint("/");
    let mut restored = Runner::boot_checkpoint_linked(
        RunnerLinks::ALL,
        contract::compile(super::kept_declared::SOURCE).unwrap(),
        Module::<1>::holding(Vec::new()),
        Kernel::with_monospace(),
        &page,
        Vec::new(),
        Default::default(),
        Default::default(),
        "/",
    )
    .unwrap();
    assert_eq!(
        derive(&restored, "cur"),
        Value::Bool(false),
        "read as current"
    );
    assert!(requested(&mut restored, "list"), "not asked again");
}

/// The same seed is not an answer to a reload's carry.
#[test]
fn a_seed_whose_refresh_failed_is_no_answer_to_a_carry() {
    let r = failed_refresh();
    let carried = r.carry();
    let mut restored = Runner::boot_carrying(
        contract::compile(super::kept_declared::SOURCE).unwrap(),
        Module::<1>::holding(Vec::new()),
        Kernel::with_monospace(),
        &carried,
        Default::default(),
        "/",
    )
    .unwrap();
    assert_eq!(
        derive(&restored, "cur"),
        Value::Bool(false),
        "read as current"
    );
    assert!(requested(&mut restored, "list"), "not asked again");
}
