//! Conformance tests for `CoreHost`, the concrete `engine/core`-backed `Host`
//! implementation inside `session/host` (LLP 1210.000 D1, D5).

use exact_diag::ids;
use exact_session_host::{
    Answered, Completion, CoreHost, Host, Record, Revisions, Through, Verdict, ENGINE,
};

const COUNTER_AND_FETCH_APP: &str = r#"routes nav
  home "/"
    detail "/items/:id"
  notfound

shape Item
  title: string

source loadItem(id: string) as shape Item
  url "https://example.test/items/{id}"

component App
  state count = 0
  state note = ""
  derive isDetail = top(nav).name == "detail"
  derive itemId = top(nav).params.id
  resource item = loadItem(itemId) when isDetail as shape Item else empty() keep
  action inc
    count = count + 1
  action openDetail
    nav = push(nav, path("detail", "42"))
  action setNote(v: string)
    note = v
  view
    column
      text `Count: ${count}` testId="count"
      text `Note: ${note}` testId="note-out"
      text `Item: ${item.title}` testId="item-title"
      button "Add" press=inc testId="inc"
      button "Detail" press=openDetail testId="open-detail"
      input value=note input=setNote aria-label="Note" testId="note-in"
"#;

fn assert_send<T: Host + Send>() {}

#[test]
fn core_host_is_send_and_executes_inputs_revisions_and_relaunch() {
    assert_send::<CoreHost>();
    let dir = tempfile::tempdir().unwrap();
    let mut host = CoreHost::from_source(COUNTER_AND_FETCH_APP, dir.path()).unwrap();

    assert_eq!(host.about().host, ENGINE);
    assert_eq!(host.about().platform, None);
    assert!(!host.about().design.is_empty());

    // Open root route
    let opened = host.send(Record::Open("/".into()));
    assert!(matches!(opened.result, Ok(Answered::Opened(Ok(ref u))) if u == "/"));
    assert!(opened.at.applied >= 1);
    assert_eq!(opened.at.presented, opened.at.applied);
    let rev_after_open = opened.at;

    // Url and no-op reads do not advance revisions
    let url = host.send(Record::Url);
    assert!(matches!(url.result, Ok(Answered::Url(ref u)) if u == "/"));
    assert_eq!(url.at, rev_after_open);

    let texts = host.send(Record::Texts("count".into()));
    assert!(matches!(texts.result, Ok(Answered::Texts(ref t)) if t == &["Count: 0"]));
    assert_eq!(texts.at, rev_after_open);

    // Press advances count and revision monotonically
    let press = host.send(Record::Press("inc".into()));
    assert!(matches!(
        press.result,
        Ok(Answered::Input {
            verdict: Verdict::Accepted,
            through: Through::Engine(_)
        })
    ));
    assert!(press.at.applied > rev_after_open.applied);
    assert_eq!(press.at.presented, press.at.applied);

    let texts = host.send(Record::Texts("count".into()));
    assert!(matches!(texts.result, Ok(Answered::Texts(ref t)) if t == &["Count: 1"]));

    // Type into field
    let typed = host.send(Record::Type {
        test_id: "note-in".into(),
        text: "hello core".into(),
    });
    assert!(matches!(
        typed.result,
        Ok(Answered::Input {
            verdict: Verdict::Accepted,
            through: Through::Engine(_)
        })
    ));
    let note = host.send(Record::Texts("note-out".into()));
    assert!(matches!(note.result, Ok(Answered::Texts(ref t)) if t == &["Note: hello core"]));

    // Whole-screen Texts("") collects visible text
    let all = host.send(Record::Texts(String::new()));
    let Ok(Answered::Texts(screen)) = all.result else {
        panic!("expected screen texts");
    };
    assert!(screen.iter().any(|t| t == "Count: 1"));
    assert!(screen.iter().any(|t| t == "Note: hello core"));

    // Relaunch resets state and revisions to launch
    let relaunched = host.send(Record::Relaunch);
    assert!(matches!(relaunched.result, Ok(Answered::Relaunched)));
    assert_eq!(relaunched.at, Revisions::default());

    let reopened = host.send(Record::Open("/".into()));
    assert!(matches!(reopened.result, Ok(Answered::Opened(Ok(ref u))) if u == "/"));
    let texts = host.send(Record::Texts("count".into()));
    assert!(matches!(texts.result, Ok(Answered::Texts(ref t)) if t == &["Count: 0"]));

    // replay_copy launches an independent fresh host
    let copy_dir = tempfile::tempdir().unwrap();
    let mut copy_host = host
        .replay_copy(copy_dir.path())
        .unwrap()
        .expect("CoreHost supports replay_copy");
    let copy_open = copy_host.send(Record::Open("/".into()));
    assert!(matches!(copy_open.result, Ok(Answered::Opened(Ok(ref u))) if u == "/"));

    // Close ends the host and refuses all subsequent records
    let closed = host.send(Record::Close);
    assert!(matches!(closed.result, Ok(Answered::Closed)));
    let after_close = host.send(Record::Url);
    assert!(
        matches!(after_close.result, Err(ref d) if d.id == ids::SESSION_NOT_RUNNING.name),
        "expected SESSION_NOT_RUNNING after close, got {after_close:?}"
    );
}

#[test]
fn core_host_enforces_capability_session_isolation_delivery_and_cancellation() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let mut host_a = CoreHost::from_source(COUNTER_AND_FETCH_APP, dir_a.path()).unwrap();
    let mut host_b = CoreHost::from_source(COUNTER_AND_FETCH_APP, dir_b.path()).unwrap();

    host_a.send(Record::Open("/".into())).result.unwrap();
    host_b.send(Record::Open("/".into())).result.unwrap();

    // Navigate to detail on both hosts to trigger `loadItem("42")`
    host_a
        .send(Record::Press("open-detail".into()))
        .result
        .unwrap();
    host_b
        .send(Record::Press("open-detail".into()))
        .result
        .unwrap();

    assert!(matches!(
        host_a.send(Record::Url).result,
        Ok(Answered::Url(ref u)) if u == "/items/42"
    ));

    let Ok(Answered::Requests(work_a)) = host_a.send(Record::Requests).result else {
        panic!("expected requests on host_a");
    };
    let Ok(Answered::Requests(work_b)) = host_b.send(Record::Requests).result else {
        panic!("expected requests on host_b");
    };
    assert_eq!(work_a.len(), 1);
    assert_eq!(work_b.len(), 1);
    assert_eq!(work_a[0].url, "https://example.test/items/42");
    assert_ne!(
        work_a[0].capability.session, work_b[0].capability.session,
        "distinct host instances must have distinct session ids"
    );

    let reply = Completion::Response {
        status: 200,
        headers: vec![],
        body: br#"{"title":"Core Ready"}"#.to_vec(),
    };

    // Another session's capability MUST be refused with WrongSession
    let wrong = host_a.send(Record::Reply {
        capability: work_b[0].capability.clone(),
        reply: reply.clone(),
    });
    assert!(
        matches!(wrong.result, Ok(Answered::Replied(Verdict::WrongSession))),
        "expected WrongSession, got {wrong:?}"
    );

    // Delivering host_a's own capability updates the UI
    let delivered = host_a.send(Record::Reply {
        capability: work_a[0].capability.clone(),
        reply: reply.clone(),
    });
    assert!(
        matches!(delivered.result, Ok(Answered::Replied(Verdict::Accepted))),
        "expected Accepted reply, got {delivered:?}"
    );
    let title = host_a.send(Record::Texts("item-title".into()));
    assert!(matches!(title.result, Ok(Answered::Texts(ref t)) if t == &["Item: Core Ready"]));

    // Re-delivering the spent capability must be refused
    let spent = host_a.send(Record::Reply {
        capability: work_a[0].capability.clone(),
        reply,
    });
    assert!(
        matches!(spent.result, Ok(Answered::Replied(Verdict::Consumed))),
        "expected Consumed for spent capability, got {spent:?}"
    );

    // Navigating Back on host_b cancels its in-flight request
    let back = host_b.send(Record::Back);
    assert!(matches!(
        back.result,
        Ok(Answered::Input {
            verdict: Verdict::Accepted,
            ..
        })
    ));
    let Ok(Answered::Cancelled(cancelled)) = host_b.send(Record::Cancelled).result else {
        panic!("expected cancelled tickets");
    };
    assert_eq!(cancelled, vec![work_b[0].capability.ticket]);
}

#[test]
fn core_host_refuses_stated_unsupported_verbs_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = CoreHost::from_source(COUNTER_AND_FETCH_APP, dir.path()).unwrap();
    host.send(Record::Open("/".into())).result.unwrap();

    for verb in ["why", "inspect", "select"] {
        assert!(
            host.about().refuses.iter().any(|v| v == verb),
            "expected `{verb}` in about.refuses"
        );
    }
    let build = host.send(Record::Build);
    assert!(
        matches!(build.result, Err(ref d) if d.id == ids::CLI_HOST_UNSUPPORTED.name),
        "expected CLI_HOST_UNSUPPORTED for Build, got {build:?}"
    );
    let inspect = host.send(Record::Inspect("count".into()));
    assert!(
        matches!(inspect.result, Err(ref d) if d.id == ids::CLI_HOST_UNSUPPORTED.name),
        "expected CLI_HOST_UNSUPPORTED for Inspect, got {inspect:?}"
    );
}
