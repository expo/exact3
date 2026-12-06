use super::{Checkpoint, DataError, DataSource, Runner};
use crate::{Answer, Outcome, Request, Store};
use exact_kernel::Kernel;
use exact_plan::{Plan, Value};

#[derive(Default)]
struct Host {
    ready: bool,
    signed_in: bool,
    asynchronous: bool,
    sends: usize,
}

fn account(state: &str) -> Value {
    Value::record(vec![Value::str(state)])
}

impl DataSource for Host {
    fn ready(&self) -> bool {
        self.ready
    }

    fn query(&mut self, name: &str, _: &[Value]) -> Result<Value, DataError> {
        assert_eq!(name, "exactAccount");
        Ok(account(if self.signed_in {
            "signed-in"
        } else {
            "signed-out"
        }))
    }

    fn answer(&mut self, _: &mut Store, name: &str, args: &[Value]) -> Result<Answer, DataError> {
        if name != "exactSignIn" {
            return self.query(name, args).map(Answer::Now);
        }
        self.sends += 1;
        if self.asynchronous {
            Ok(Answer::Later(Request::get("https://example.test/sign-in")))
        } else {
            self.signed_in = true;
            Ok(Answer::Now(Value::record(vec![Value::Bool(true)])))
        }
    }

    fn parse(
        &mut self,
        _: &mut Store,
        name: &str,
        _: &[Value],
        _: Outcome,
    ) -> Result<Answer, DataError> {
        assert_eq!(name, "exactSignIn");
        self.signed_in = true;
        Ok(Answer::Now(Value::record(vec![Value::Bool(true)])))
    }
}

fn plan() -> Plan {
    contract::compile("shape Account\n  state: string\nshape Attempt\n  ok: bool\ncomponent App\n  resource account = exactAccount() as shape Account\n  mutation attempt as shape Attempt queue\n  action signIn\n    send attempt = exactSignIn()\n  view\n    text account.state\n").unwrap()
}

fn boot(host: Host) -> Runner<Host> {
    Runner::boot(
        plan(),
        host,
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap()
}

#[test]
fn account_resource_resettles_after_sign_in() {
    let mut runner = boot(Host {
        ready: true,
        ..Host::default()
    });
    assert_eq!(
        runner.shown_resource("account"),
        Some(&account("signed-out"))
    );
    runner.act("signIn", vec![]).unwrap();
    assert_eq!(runner.data().sends, 1);
    assert_eq!(
        runner.shown_resource("account"),
        Some(&account("signed-in"))
    );
    let cold = boot(Host {
        ready: true,
        signed_in: true,
        ..Host::default()
    });
    assert_eq!(
        runner.shown_resource("account"),
        cold.shown_resource("account")
    );
}

#[test]
fn queued_account_sends_run_while_app_data_is_unready() {
    let mut runner = boot(Host {
        asynchronous: true,
        ..Host::default()
    });
    runner.act("signIn", vec![]).unwrap();
    let [first]: [_; 1] = runner.take_requests().try_into().unwrap();
    runner.act("signIn", vec![]).unwrap();
    assert!(runner.take_requests().is_empty());
    assert_eq!(runner.queued(), [("attempt".into(), 1)]);
    runner
        .fulfill(first.ticket, Outcome::Storage(vec![]))
        .unwrap();
    let due = runner.timer_due_ms().expect("the queued sign-in is due");
    runner.advance(due).unwrap();
    let [second]: [_; 1] = runner.take_requests().try_into().unwrap();
    assert_ne!(first.ticket, second.ticket);
    assert_eq!(runner.data().sends, 2);
    assert!(!runner.data().ready);
}

#[test]
fn settlement_reads_the_admitted_source_boundary() {
    let plan = contract::compile(
        "shape Account\n  state: string\ncomponent App\n  resource account = exactAccount() as shape Account else empty(state=\"loading\")\n  action retry\n    refresh account\n  view\n    text account.state\n",
    )
    .unwrap();
    for seed in [false, true] {
        let mut runner = Runner::boot(
            plan.clone(),
            Host::default(),
            Kernel::with_monospace(),
            Default::default(),
            "/",
        )
        .unwrap();
        assert!(runner.resource_sources()[0].host_owned());
        assert_eq!(
            runner.shown_resource("account"),
            Some(&account("signed-out"))
        );
        runner.data.signed_in = true;
        if seed {
            runner.keeping.sources[0] = exact_plan::ResourceSource::Ordinary;
        }
        runner.act("retry", vec![]).unwrap();
        assert_eq!(
            runner.shown_resource("account"),
            Some(&account(if seed { "loading" } else { "signed-in" }))
        );
    }
}

#[test]
fn ordinary_resources_boot_without_account_classification() {
    let hello = contract::compile(include_str!("../../../apps/hello/app.contract")).unwrap();
    let links = super::RunnerLinks::required(&hello);
    assert!(links.requests.is_none());
    // The general-purpose runner also skips this entry for a resource-free plan.
    let seeded = super::RunnerLinks {
        requests: Some(&super::RequestLinks::NO_CLASSIFICATION),
        ..links
    };
    Runner::boot_fresh_with_delivery_linked(
        seeded,
        hello,
        Host::default(),
        Kernel::with_monospace(),
        Vec::new(),
        Default::default(),
        Default::default(),
        "/",
    )
    .unwrap();

    let plan = contract::compile(
        "shape Account\n  state: string\ncomponent App\n  resource note = publicNote() as shape Account\n  view\n    text note.state\n",
    )
    .unwrap();
    struct PublicNote;
    impl DataSource for PublicNote {
        fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
            assert_eq!(source, "publicNote");
            Ok(account("public"))
        }
    }
    let links = super::RunnerLinks::required(&plan);
    let runner = Runner::boot_fresh_with_delivery_linked(
        links,
        plan,
        PublicNote,
        Kernel::with_monospace(),
        Vec::new(),
        Default::default(),
        Default::default(),
        "/",
    )
    .unwrap();
    assert!(runner.resource_sources().is_empty());
    assert_eq!(runner.shown_resource("note"), Some(&account("public")));

    let refusal = Runner::boot_fresh_with_delivery_linked(
        links,
        self::plan(),
        Host::default(),
        Kernel::with_monospace(),
        Vec::new(),
        Default::default(),
        Default::default(),
        "/",
    )
    .err()
    .unwrap();
    assert!(
        matches!(&refusal, super::RunnerError::Data { resource, error: DataError::Unavailable(message) }
            if resource == "plan" && message.contains("account resource classification")),
        "{refusal:?}"
    );
}

#[test]
fn account_answers_never_enter_or_seed_a_document_checkpoint() {
    let mut runner = boot(Host {
        signed_in: true,
        ..Host::default()
    });
    assert_eq!(
        runner.shown_resource("account"),
        Some(&account("signed-in"))
    );
    assert!(runner.document_checkpoint("/").answers.is_empty());

    let checkpoint = Checkpoint {
        answers: vec![(
            "account".into(),
            "exactAccount".into(),
            vec![],
            account("signed-in"),
        )],
        ..Checkpoint::default()
    };
    runner.resources[0].state = None;
    assert_eq!(runner.seed_checkpoint(&checkpoint), (vec![false], vec![]));
    assert!(runner.resources[0].state.is_none());

    let runner = Runner::boot_checkpoint(
        plan(),
        Host::default(),
        Kernel::with_monospace(),
        &checkpoint,
        vec![],
        Default::default(),
        Default::default(),
        "/",
    )
    .unwrap();
    assert_eq!(
        runner.shown_resource("account"),
        Some(&account("signed-out"))
    );
}

#[test]
fn account_dependent_answers_never_enter_or_seed_a_document_checkpoint() {
    const SUBJECT: &str = "another-account";
    struct Notes(bool);
    impl DataSource for Notes {
        fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {
            Ok(match source {
                "exactAccount" => {
                    let (state, subject) = if self.0 {
                        ("signed-in", SUBJECT)
                    } else {
                        ("signed-out", "")
                    };
                    Value::record(vec![Value::str(state), Value::str(subject)])
                }
                "notesFor" | "signedInNotes" | "sharedNotes" => {
                    account(if self.0 { SUBJECT } else { "" })
                }
                "pickedNotes" => account(if args == [Value::str(SUBJECT)] {
                    SUBJECT
                } else {
                    ""
                }),
                "publicNotes" => account("public"),
                _ => panic!("unexpected source {source}"),
            })
        }
    }
    let plan = contract::compile(include_str!(
        "../../../contract/tests/fixtures/account/dependent.contract"
    ))
    .unwrap();
    let mut signed_in = Runner::boot(
        plan.clone(),
        Notes(true),
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    signed_in.act("pick", vec![]).unwrap();
    let names = ["notes", "gated", "shared", "picked"];
    for name in names {
        assert_eq!(signed_in.shown_resource(name), Some(&account(SUBJECT)));
    }
    let mut checkpoint = signed_in.document_checkpoint("/");
    assert_eq!(
        checkpoint.answers,
        [(
            "publicNote".into(),
            "publicNotes".into(),
            vec![],
            account("public")
        )]
    );
    for (name, source, args) in [
        ("notes", "notesFor", vec![Value::str(SUBJECT)]),
        ("gated", "signedInNotes", vec![]),
        ("shared", "sharedNotes", vec![Value::str(SUBJECT)]),
        ("picked", "pickedNotes", vec![Value::str("")]),
    ] {
        checkpoint
            .answers
            .push((name.into(), source.into(), args, account(SUBJECT)));
    }
    for row in &mut signed_in.resources {
        row.state = None;
    }
    assert_eq!(
        signed_in.seed_checkpoint(&checkpoint),
        (vec![false, false, false, false, false, true], vec![])
    );
    let signed_out = Runner::boot_checkpoint(
        &plan,
        Notes(false),
        Kernel::with_monospace(),
        &checkpoint,
        vec![],
        Default::default(),
        Default::default(),
        "/",
    )
    .unwrap();
    for name in names {
        assert_eq!(signed_out.shown_resource(name), Some(&account("")));
    }
    assert_eq!(
        signed_out.shown_resource("publicNote"),
        Some(&account("public"))
    );
}

#[test]
fn credentialed_profiles_never_enter_or_seed_a_document_checkpoint() {
    struct ProfileHost(bool);
    impl DataSource for ProfileHost {
        fn revision(&self) -> Option<&str> {
            Some("profile-logic")
        }

        fn grants(&self) -> &str {
            "secret.keep auth.token\nnet.fetch https://example.test"
        }

        fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
            assert_eq!(source, "exactAccount");
            Ok(account(if self.0 { "signed-in" } else { "signed-out" }))
        }
    }

    const SUBJECT: &str = "profile-for-account-a";
    for header in ["Authorization", "X-Access-Key"] {
        let mut plan = contract::compile(&format!(
            "shape Account\n  state: string\nshape Profile\n  subject: string\nsource whoAmI() as shape Profile\n  url \"https://example.test/me\"\n  header \"{header}\" \"Bearer {{secret:auth.token}}\"\ncomponent App\n  resource account = exactAccount() as shape Account\n  resource profile = whoAmI() when account.state == \"signed-in\" as shape Profile else empty(subject=\"\")\n  view\n    text profile.subject\n"
        ))
        .unwrap();
        let alias = exact_plan::StrId(plan.strings.len() as u32);
        plan.strings.push("whoAmI");
        plan.resources[1].source = alias;
        assert!(matches!(
            plan.resource_sources()[1],
            exact_plan::ResourceSource::CredentialedFetch
        ));
        let mut signed_in = Runner::boot_stored(
            plan.clone(),
            ProfileHost(true),
            Kernel::with_monospace(),
            vec![("auth.token".into(), b"test-credential".to_vec())],
            Default::default(),
            "/",
        )
        .unwrap();
        let [request]: [_; 1] = signed_in.take_requests().try_into().unwrap();
        signed_in
            .fulfill(
                request.ticket,
                Outcome::Response(crate::Response {
                    status: 200,
                    headers: Vec::new(),
                    body: format!(r#"{{"subject":"{SUBJECT}"}}"#).into_bytes(),
                }),
            )
            .unwrap();
        let rendered = |runner: &Runner<ProfileHost>| {
            runner
                .kernel()
                .export(None)
                .unwrap()
                .windows(SUBJECT.len())
                .any(|part| part == SUBJECT.as_bytes())
        };
        assert!(rendered(&signed_in));
        let mut checkpoint = signed_in.document_checkpoint("/");
        assert_eq!(checkpoint.logic.as_deref(), Some("profile-logic"));
        assert!(
            checkpoint.answers.is_empty(),
            "checkpoint saved {header} answers"
        );
        let reopen = |checkpoint: &Checkpoint| {
            Runner::boot_checkpoint(
                &plan,
                ProfileHost(false),
                Kernel::with_monospace(),
                checkpoint,
                vec![],
                Default::default(),
                Default::default(),
                "/",
            )
            .unwrap()
        };
        assert!(!rendered(&reopen(&checkpoint)));
        checkpoint
            .answers
            .push(("profile".into(), "whoAmI".into(), vec![], account(SUBJECT)));
        let restored = reopen(&checkpoint);
        assert_eq!(restored.shown_resource("profile"), Some(&account("")));
        assert!(!rendered(&restored));
    }
}

const PRIVATE: &str = "subject-of-account-a";

/// The signed-in subject's notes, answered only to a request whose
/// arguments name that subject; the public sources answer everyone alike.
struct Private(bool);

impl Private {
    fn subject(&self) -> &'static str {
        if self.0 {
            PRIVATE
        } else {
            ""
        }
    }
}

impl DataSource for Private {
    fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {
        Ok(match source {
            "exactAccount" => Value::record(vec![
                Value::str(if self.0 { "signed-in" } else { "signed-out" }),
                Value::str(self.subject()),
            ]),
            "accountNotes" => Value::list(vec![account(self.subject())]),
            "sharedNotes" => Value::list(vec![account("shared")]),
            "publicNotes" => account("public"),
            // What a task an account gates turns on.
            "activeNotes" if args == [Value::str("on")] => account(PRIVATE),
            _ if args.contains(&Value::str(PRIVATE)) => account(PRIVATE),
            _ => account(""),
        })
    }

    fn answer(&mut self, _: &mut Store, name: &str, args: &[Value]) -> Result<Answer, DataError> {
        if name == "exactSignIn" {
            return Ok(Answer::Now(account(self.subject())));
        }
        self.query(name, args).map(Answer::Now)
    }
}

/// Presses each test id signed in, then checks that each `private` row shows
/// the subject's note, is account-scoped, and neither enters the document
/// checkpoint nor is seeded from one, while each `public` row is kept and seeded.
fn private_answers_stay_out(
    requests: &'static super::RequestLinks,
    source: &str,
    presses: &[&str],
    private: &[(&str, &str)],
    public: &[&str],
) {
    let plan = contract::compile(source).unwrap();
    let links = super::RunnerLinks::required(&plan);
    assert!(plan.needs_account_classification());
    let links = super::RunnerLinks {
        requests: Some(requests),
        ..links
    };
    let mut runner = Runner::boot_fresh_with_delivery_linked(
        links,
        plan.clone(),
        Private(true),
        Kernel::with_monospace(),
        Vec::new(),
        Default::default(),
        Default::default(),
        "/",
    )
    .unwrap();
    for test_id in presses {
        let key = runner.kernel().find_by_test_id(test_id)[0];
        let view = runner.kernel().node_by_key(key).unwrap().id;
        runner.dispatch(view, super::Event::Press).unwrap();
    }
    // A send's `then` runs as its own commit once its answer has landed.
    if let Some(due) = runner.timer_due_ms() {
        runner.advance(due).unwrap();
    }
    let row = |name: &str| {
        let names = plan.resources.iter().map(|row| plan.str(row.name));
        names.clone().position(|row| row == name).unwrap()
    };
    let mut checkpoint = runner.document_checkpoint("/");
    let kept: Vec<_> = checkpoint.answers.iter().map(|a| a.0.as_str()).collect();
    assert_eq!(kept, public, "the document checkpoint's answers");
    for &(name, asked) in private {
        assert_eq!(
            runner.shown_resource(name),
            Some(&account(PRIVATE)),
            "{name}"
        );
        assert!(
            runner.resource_sources()[row(name)].account_scoped(),
            "{name}"
        );
        // What a signed-out boot asks, answered with the subject's note.
        checkpoint.answers.push((
            name.into(),
            asked.into(),
            vec![Value::str("")],
            account(PRIVATE),
        ));
    }
    for row in &mut runner.resources {
        row.state = None;
    }
    let (seeded, _) = runner.seed_checkpoint(&checkpoint);
    for &(name, _) in private {
        assert!(!seeded[row(name)], "{name} was seeded from a checkpoint");
    }
    for name in public {
        assert!(seeded[row(name)], "{name} was not seeded");
    }
    let signed_out = Runner::boot_checkpoint_linked(
        links,
        &plan,
        Private(false),
        Kernel::with_monospace(),
        &checkpoint,
        vec![],
        Default::default(),
        Default::default(),
        "/",
    )
    .unwrap();
    let export = signed_out.kernel().export(None).unwrap();
    assert!(!export
        .windows(PRIVATE.len())
        .any(|w| w == PRIVATE.as_bytes()));
}

const PICKED_BY_HANDLER: &str = "shape Account\n  state: string\n  subject: string\nshape Note\n  subject: string\ncomponent App\n  state who = \"\"\n  action pick(v: string)\n    who = v\n  resource account = exactAccount() as shape Account\n  resource picked = pickedNotes(who) as shape Note\n  resource publicNote = publicNotes() as shape Note\n  view\n    column\n      button \"Pick\" press=pick(account.subject) testId=\"pick\"\n      text picked.subject\n      text publicNote.subject\n";

#[test]
fn handler_arguments_carry_account_reads_into_written_state() {
    private_answers_stay_out(
        &super::RequestLinks::LINKED,
        PICKED_BY_HANDLER,
        &["pick"],
        &[("picked", "pickedNotes")],
        &["publicNote"],
    );
}

#[test]
fn opened_rows_of_an_account_list_stay_out_of_checkpoints() {
    // `open` reads the row its button is in, `pick` the row one `for` out
    // and `share` the public row it is in.
    private_answers_stay_out(
        &super::RequestLinks::LINKED,
        "shape Account\n  state: string\n  subject: string\nshape Note\n  subject: string\ncomponent App\n  state opened = \"\"\n  state chosen = \"\"\n  state shared = \"\"\n  action open(v: string)\n    opened = v\n  action pick(v: string)\n    chosen = v\n  action share(v: string)\n    shared = v\n  resource account = exactAccount() as shape Account\n  resource mine = accountNotes(account.subject) as shape Note[]\n  resource others = sharedNotes() as shape Note[]\n  resource detail = noteDetail(opened) as shape Note\n  resource pickedDetail = pickedNotes(chosen) as shape Note\n  resource sharedDetail = sharedDetail(shared) as shape Note\n  resource publicNote = publicNotes() as shape Note\n  view\n    column\n      for n in mine key=n.subject\n        button \"Open\" press=open(n.subject) testId=\"open\"\n        for o in others key=o.subject\n          button \"Pick\" press=pick(n.subject) testId=\"pick\"\n          button \"Share\" press=share(o.subject) testId=\"share\"\n      text detail.subject\n      text pickedDetail.subject\n      text sharedDetail.subject\n      text publicNote.subject\n",
        &["open", "pick", "share"],
        &[("detail", "noteDetail"), ("pickedDetail", "pickedNotes")],
        &["others", "sharedDetail", "publicNote"],
    );
}

#[test]
fn account_send_replies_stay_out_of_checkpoints() {
    private_answers_stay_out(
        &super::RequestLinks::LINKED,
        "shape Attempt\n  message: string\nshape Note\n  subject: string\ncomponent App\n  state who = \"\"\n  mutation attempt as shape Attempt queue then landed\n  action signIn\n    send attempt = exactSignIn()\n  action landed\n    match attempt\n      case some(a)\n        who = a.message\n      case none\n        who = \"\"\n  derive replied = match attempt { case some(a) => a.message, case none => \"\" }\n  resource picked = pickedNotes(who) as shape Note\n  resource echoed = echoedNotes(replied) as shape Note\n  resource publicNote = publicNotes() as shape Note\n  view\n    column\n      button \"Sign in\" press=signIn testId=\"sign-in\"\n      text picked.subject\n      text echoed.subject\n      text publicNote.subject\n",
        &["sign-in"],
        &[("picked", "pickedNotes"), ("echoed", "echoedNotes")],
        &["publicNote"],
    );
}

#[test]
fn a_classifier_without_dependency_edges_fails_the_checkpoint_check() {
    let seeded = std::panic::catch_unwind(|| {
        private_answers_stay_out(
            &super::RequestLinks::DIRECT_ONLY,
            PICKED_BY_HANDLER,
            &["pick"],
            &[("picked", "pickedNotes")],
            &["publicNote"],
        )
    })
    .expect_err("the seeded classifier must be refused");
    let message = seeded.downcast_ref::<String>().unwrap();
    assert!(message.contains("document checkpoint"), "{message}");
}

#[test]
fn replies_from_account_and_credentialed_sends_classify_their_readers() {
    let credentialed = |header: &str| {
        format!("shape Profile\n  subject: string\nsource whoAmI() as shape Profile\n  url \"https://example.test/me\"\n  header {header}\ncomponent App\n  state who = \"\"\n  mutation me as shape Profile then remember\n  action ask\n    send me = whoAmI()\n  action remember\n    match me\n      case some(p)\n        who = p.subject\n      case none\n        who = \"\"\n  resource notes = notesFor(who) as shape Profile\n  resource publicNote = publicNotes() as shape Profile\n  view\n    column\n      button \"Ask\" press=ask\n      text notes.subject + publicNote.subject\n")
    };
    let sent = |source: &str, then: &str, reads: &str| {
        format!("shape Attempt\n  message: string\nshape Note\n  subject: string\ncomponent App\n  state answered = false\n  state who = \"\"\n  mutation attempt as shape Attempt queue then landed\n  action signIn\n    send attempt = {source}()\n  action landed\n    {then}\n  derive why = {reads}\n  resource flagged = flaggedNotes(answered) as shape Note\n  resource read = readNotes(why) as shape Note\n  resource publicNote = publicNotes() as shape Note\n  view\n    column\n      button \"Sign in\" press=signIn\n      text flagged.subject + read.subject + publicNote.subject\n")
    };
    let failure = "match failure(attempt) { case some(f) => f.message, case none => \"\" }";
    let (dependent, ordinary) = (true, false);
    for (source, expected) in [
        (
            credentialed("\"Authorization\" \"Bearer {secret:auth.token}\""),
            vec![dependent, ordinary],
        ),
        (credentialed("\"Accept\" \"application/json\""), vec![]),
        (
            sent("exactSignIn", "answered = true", failure),
            vec![dependent, dependent, ordinary],
        ),
        (
            sent("exactSignIn", "who = \"\"", "pending(attempt)"),
            vec![ordinary, dependent, ordinary],
        ),
        (sent("signIn", "answered = true", failure), vec![]),
    ] {
        let plan = contract::compile(&source).unwrap();
        let sources = plan.resource_sources();
        let dependents: Vec<_> = (sources.iter())
            .map(|source| {
                matches!(
                    source,
                    exact_plan::ResourceSource::AccountDependent { host_owned: false }
                )
            })
            .collect();
        assert_eq!(dependents, expected, "{source}");
        assert_eq!(plan.needs_account_classification(), !expected.is_empty());
    }
}

const TASK_GATED: &str = "shape Account\n  state: string\n  subject: string\nshape Note\n  subject: string\ncomponent App\n  state active = \"\"\n  action markActive\n    active = \"on\"\n  resource account = exactAccount() as shape Account\n  resource activeNotes = activeNotes(active) as shape Note\n  resource publicNote = publicNotes() as shape Note\n  task watch when account.state == \"signed-in\"\n    after(10, markActive)\n  view\n    column\n      text activeNotes.subject\n      text publicNote.subject\n";

#[test]
fn a_task_gated_on_the_account_carries_it_into_its_action() {
    private_answers_stay_out(
        &super::RequestLinks::LINKED,
        TASK_GATED,
        &[],
        &[("activeNotes", "activeNotes")],
        &["publicNote"],
    );
}

const NESTED_PICK: &str = "shape Account\n  state: string\n  subject: string\nshape Note\n  subject: string\ncomponent App\n  state opened = \"\"\n  state chosen = \"\"\n  state shared = \"\"\n  action open(v: string)\n    opened = v\n  action pick(v: string)\n    chosen = v\n  action share(v: string)\n    shared = v\n  resource account = exactAccount() as shape Account\n  resource mine = accountNotes(account.subject) as shape Note[]\n  resource others = sharedNotes() as shape Note[]\n  resource detail = noteDetail(opened) as shape Note\n  resource pickedDetail = pickedNotes(chosen) as shape Note\n  resource sharedDetail = sharedDetail(shared) as shape Note\n  resource publicNote = publicNotes() as shape Note\n  view\n    column\n      for n in mine key=n.subject\n        button \"Open\" press=open(n.subject) testId=\"open\"\n        for o in others key=o.subject\n          button \"Pick\" press=pick(n.subject) testId=\"pick\"\n          button \"Share\" press=share(o.subject) testId=\"share\"\n      text detail.subject\n      text pickedDetail.subject\n      text sharedDetail.subject\n      text publicNote.subject\n";

/// The plan with every item, binding and position read as the innermost
/// frame's: a classifier that ignores depth, as an input.
fn depth_ignored(plan: &Plan) -> Vec<exact_plan::ResourceSource> {
    let mut seeded = plan.clone();
    let mut code = seeded.code.to_vec();
    plan.each_code(&mut |c| {
        for i in crate::vm::instructions(plan.code(c)).flatten() {
            use exact_plan::Opcode::{LoadBound, LoadIndex, LoadItem};
            if matches!(i.op, LoadItem | LoadBound | LoadIndex) {
                let at = c.offset as usize + i.pc + 1;
                code[at..at + 2].copy_from_slice(&0u16.to_le_bytes());
            }
        }
    });
    seeded.code = code.into();
    seeded.resource_sources()
}

/// The plan with its account sends renamed: a classifier whose replies are
/// no roots, as the one before reply slots were.
fn replies_unrooted(plan: &Plan) -> Vec<exact_plan::ResourceSource> {
    let mut seeded = plan.clone();
    let names: Vec<_> = (plan.strings.iter().enumerate())
        .filter(|(_, text)| exact_plan::is_account_source(text))
        .map(|(id, _)| id)
        .collect();
    for id in names {
        seeded.strings.set(id, "seededSource");
    }
    let sources = seeded.resource_sources();
    if sources.is_empty() {
        vec![exact_plan::ResourceSource::Ordinary; plan.resources.len()]
    } else {
        sources
    }
}

/// The plan with its tasks ungated: a classifier that reads no task gate.
fn tasks_ungated(plan: &Plan) -> Vec<exact_plan::ResourceSource> {
    let mut seeded = plan.clone();
    for row in &mut seeded.timers {
        (row.gated, row.keyed) = (false, false);
    }
    seeded.resource_sources()
}

/// A seeded request link, the plan and presses it is checked with, and the
/// rows it must keep private and public.
type SeedCase<'a> = (
    &'static super::RequestLinks,
    &'a str,
    &'a [&'a str],
    &'a [(&'a str, &'a str)],
    &'a [&'a str],
);

#[test]
fn seeded_classifiers_fail_the_checkpoint_check() {
    const DEPTH: super::RequestLinks = super::RequestLinks::seeded(depth_ignored);
    const REPLIES: super::RequestLinks = super::RequestLinks::seeded(replies_unrooted);
    const TASKS: super::RequestLinks = super::RequestLinks::seeded(tasks_ungated);
    let replies = "shape Attempt\n  message: string\nshape Note\n  subject: string\ncomponent App\n  state who = \"\"\n  mutation attempt as shape Attempt queue then landed\n  action signIn\n    send attempt = exactSignIn()\n  action landed\n    match attempt\n      case some(a)\n        who = a.message\n      case none\n        who = \"\"\n  resource picked = pickedNotes(who) as shape Note\n  resource publicNote = publicNotes() as shape Note\n  view\n    column\n      button \"Sign in\" press=signIn testId=\"sign-in\"\n      text picked.subject\n      text publicNote.subject\n";
    let cases: [SeedCase; 3] = [
        (
            &DEPTH,
            NESTED_PICK,
            &["open", "pick", "share"],
            &[("detail", "noteDetail"), ("pickedDetail", "pickedNotes")],
            &["others", "sharedDetail", "publicNote"],
        ),
        (
            &REPLIES,
            replies,
            &["sign-in"],
            &[("picked", "pickedNotes")],
            &["publicNote"],
        ),
        (
            &TASKS,
            TASK_GATED,
            &[],
            &[("activeNotes", "activeNotes")],
            &["publicNote"],
        ),
    ];
    for (requests, source, presses, private, public) in cases {
        // The same check passes with the classifier.
        private_answers_stay_out(
            &super::RequestLinks::LINKED,
            source,
            presses,
            private,
            public,
        );
        let seeded = std::panic::catch_unwind(|| {
            private_answers_stay_out(requests, source, presses, private, public)
        })
        .expect_err("the seeded classifier must be refused");
        let message = seeded.downcast_ref::<String>().unwrap();
        assert!(message.contains("document checkpoint"), "{message}");
    }
}

#[test]
fn tasks_sequences_and_refreshes_classify_by_what_they_run() {
    let head = "shape Account\n  state: string\nshape Note\n  subject: string\ncomponent App\n  state ready = true\n  state done = \"\"\n  action finished\n    done = \"x\"\n  resource account = exactAccount() as shape Account\n  resource doneNotes = doneNotes(done) as shape Note\n  resource publicNote = publicNotes() as shape Note\n";
    let tail = "  view\n    text doneNotes.subject + publicNote.subject\n";
    let signed_in = "account.state == \"signed-in\"";
    let (dependent, ordinary) = (true, false);
    let case = |body: String| format!("{head}{body}{tail}");
    for (source, expected) in [
        (
            case(format!("  task t when ready key={signed_in}\n    after(10, finished)\n")),
            [ordinary, dependent, ordinary],
        ),
        (
            case(format!("  sequence s when {signed_in}\n    play([], bpm=120, ended=finished)\n")),
            [ordinary, dependent, ordinary],
        ),
        (
            case(format!("  sequence s when ready key={signed_in}\n    play([], bpm=120, ended=finished)\n")),
            [ordinary, dependent, ordinary],
        ),
        (
            case(format!("  sequence s when ready\n    play([], bpm={signed_in} ? 120 : 60, ended=finished)\n")),
            [ordinary, dependent, ordinary],
        ),
        (
            case("  sequence s when ready\n    play([], bpm=120, ended=finished)\n".into()),
            [ordinary, ordinary, ordinary],
        ),
        // A refresh asks the account again and reads nothing of it.
        (
            case("  action again\n    refresh account\n    done = \"y\"\n".into()),
            [ordinary, ordinary, ordinary],
        ),
    ] {
        let plan = contract::compile(&source).unwrap();
        assert!(plan.needs_account_classification(), "{source}");
        let sources = plan.resource_sources();
        let dependents: Vec<_> = (sources.iter())
            .map(|source| {
                matches!(
                    source,
                    exact_plan::ResourceSource::AccountDependent { host_owned: false }
                )
            })
            .collect();
        assert_eq!(dependents, expected, "{source}");
    }
}

#[test]
fn a_refresh_leaves_the_resources_it_writes_for_eligible_for_the_checkpoint() {
    private_answers_stay_out(
        &super::RequestLinks::LINKED,
        "shape Account\n  state: string\n  subject: string\nshape Note\n  subject: string\ncomponent App\n  state picked = \"\"\n  action again\n    refresh account\n    picked = \"x\"\n  resource account = exactAccount() as shape Account\n  resource pickedNote = pickedNotes(picked) as shape Note\n  resource publicNote = publicNotes() as shape Note\n  view\n    column\n      button \"Again\" press=again testId=\"again\"\n      text pickedNote.subject\n      text publicNote.subject\n",
        &["again"],
        &[],
        &["pickedNote", "publicNote"],
    );
}

/// `depth` loops, each one's subject reading the loop around it twice, and a
/// handler in the innermost reading its item.
fn nested_loops(depth: usize) -> String {
    use std::fmt::Write;
    let mut source = String::from("shape Account\n  state: string\n  subject: string\nshape Row\n  id: string\nshape Note\n  subject: string\ncomponent App\n  state chosen = \"\"\n  action pick(v: string)\n    chosen = v\n  resource account = exactAccount() as shape Account\n  resource rows = accountRows(account.subject) as shape Row[]\n  resource picked = pickedNotes(chosen) as shape Note\n  resource publicNote = publicNotes() as shape Note\n  view\n    column\n      for r0 in rows key=r0.id\n");
    let mut indent = String::from("        ");
    for level in 1..depth {
        let outer = level - 1;
        writeln!(
            source,
            "{indent}for r{level} in r{outer}.id == r{outer}.id ? rows : rows key=r{level}.id"
        )
        .unwrap();
        indent.push_str("  ");
    }
    writeln!(
        source,
        "{indent}button \"Pick\" press=pick(r{}.id)",
        depth - 1
    )
    .unwrap();
    source + "      text picked.subject + publicNote.subject\n"
}

/// Each region's subject is one node, scanned once: thirty loops, each
/// reading the one around it twice, classify as fast as three.
#[test]
fn nested_loop_subjects_are_scanned_once_each() {
    for depth in [3, 30] {
        let plan = contract::compile(&nested_loops(depth)).unwrap();
        assert_eq!(plan.regions.len(), depth);
        let start = std::time::Instant::now();
        let sources = plan.resource_sources();
        let elapsed = start.elapsed();
        let dependents: Vec<_> = (sources.iter())
            .map(|source| matches!(source, exact_plan::ResourceSource::AccountDependent { .. }))
            .collect();
        assert_eq!(dependents, [false, true, true, false], "depth {depth}");
        // A walk that re-reads each frame's subject per read takes 2^depth scans.
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "depth {depth}: {elapsed:?}"
        );
    }
}

/// A host whose account note is the signed-in subject's, and whose public
/// note is everyone's; `ready` false leaves answers to the kept seeds.
struct KeptNotes {
    signed_in: bool,
    ready: bool,
}

impl DataSource for KeptNotes {
    fn ready(&self) -> bool {
        self.ready
    }

    fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {
        let subject = if self.signed_in { PRIVATE } else { "" };
        Ok(match source {
            "exactAccount" => Value::record(vec![Value::str("signed-in"), Value::str(subject)]),
            "notesFor" => account(args[0].as_str().unwrap_or("")),
            "publicNotes" => account("public"),
            _ => panic!("unexpected source {source}"),
        })
    }
}

/// Both note sources as kept module sources (LLP 1133.015 D4).
fn kept_module_plan() -> Plan {
    let plan = contract::compile("shape Account\n  state: string\n  subject: string\nshape Note\n  subject: string\ncomponent App\n  resource account = exactAccount() as shape Account\n  resource notes = notesFor(account.subject) as shape Note else empty(subject=\"\")\n  resource publicNote = publicNotes() as shape Note else empty(subject=\"\")\n  view\n    text notes.subject + publicNote.subject\n").unwrap();
    let ty = plan.resources[1].ty;
    let mut b = exact_plan::builder::PlanBuilder::from_plan(plan);
    let string = b.primitive(exact_plan::TypeKind::String);
    for (name, params) in [("notesFor", &[string][..]), ("publicNotes", &[][..])] {
        let source = b.source(name, params, ty);
        let interface = ("notes", "@fixture/notes");
        b.module(
            source,
            interface,
            name,
            false,
            true,
            "never",
            "",
            r#"{"kept":true}"#,
        );
    }
    b.finish().unwrap()
}

#[test]
fn kept_module_answers_of_one_account_are_never_kept_or_seeded() {
    let plan = kept_module_plan();
    let row = |name: &str| {
        (plan.resources.iter())
            .position(|r| plan.str(r.name) == name)
            .unwrap()
    };
    assert!(super::kept::kept_module(&plan, row("notes")));
    assert!(super::kept::kept_module(&plan, row("publicNote")));
    let name = super::kept::kept_name;
    let mut signed_in = Runner::boot(
        plan.clone(),
        KeptNotes {
            signed_in: true,
            ready: true,
        },
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    assert!(signed_in.resource_sources()[row("notes")].account_scoped());
    assert!(!signed_in.resource_sources()[row("publicNote")].account_scoped());
    // A live module source answers through its module; settlement then
    // keeps the answer here. The public note is kept, the account's is not.
    signed_in.keep_answer(row("notes"), &[Value::str(PRIVATE)], &account(PRIVATE));
    signed_in.keep_answer(row("publicNote"), &[], &account("public"));
    let public = signed_in
        .store
        .kept(&name("publicNote"))
        .map(<[u8]>::to_vec);
    assert!(public.is_some());
    assert!(signed_in.store.kept(&name("notes")).is_none());

    // An entry kept for the account before, at the next launch signed out.
    let planted = super::kept::encode(&[Value::str(PRIVATE)], &account(PRIVATE));
    let snapshot = vec![
        (name("notes"), planted),
        (name("publicNote"), public.unwrap()),
    ];
    let signed_out = Runner::boot_stored(
        plan,
        KeptNotes {
            signed_in: false,
            ready: false,
        },
        Kernel::with_monospace(),
        snapshot,
        Default::default(),
        "/",
    )
    .unwrap();
    assert_ne!(signed_out.shown_resource("notes"), Some(&account(PRIVATE)));
    assert_eq!(
        signed_out.shown_resource("publicNote"),
        Some(&account("public"))
    );
    assert!(signed_out.store.kept(&name("notes")).is_none());
    assert!(signed_out.store.kept(&name("publicNote")).is_some());
}
