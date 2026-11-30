use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::rc::Rc;
use std::time::Instant;

use exact_sync_api::{
    Availability, Batch, CallError, Commit, Dismissed, Edit, Edited, Failure, Handle, Installed,
    Intent, Owner, Poll, Port, Rows, Session, Settlement, Stopped, Stored, Written,
};
use exact_sync_client::ReferenceClient;
use exact_sync_reference::{Limits as ServerLimits, Server};
use exact_sync_search::{
    judge::rows_after,
    store::{Contents, Fate, ModelPort, StoreFailure, FATES},
    wire::{self, Reply, Response},
};

use road_driver::{
    add, add_at, assert_reads, caller_operation, draft, handle, refused_add, server, INCARNATION,
    INSTALLATION, LIMITS, OTHER_INSTALLATION,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Reopening {
    #[default]
    Succeeds,
    LoadFails,
    CertResultLost,
}

const REOPENINGS: [Reopening; 3] = [
    Reopening::Succeeds,
    Reopening::LoadFails,
    Reopening::CertResultLost,
];

#[derive(Debug)]
struct Driver {
    model: ModelPort,
    reopen: Reopening,
    edit_trace: Option<EditTrace>,
    loads: u64,
    commits: u64,
}

impl Default for Driver {
    fn default() -> Self {
        Self {
            model: ModelPort::new(LIMITS, usize::MAX),
            reopen: Reopening::Succeeds,
            edit_trace: None,
            loads: 0,
            commits: 0,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct DrivenPort(Rc<RefCell<Driver>>);

impl DrivenPort {
    fn choose(&self, fate: Fate, reopen: Reopening) {
        let mut driver = self.0.borrow_mut();
        driver.model.choose_fate(fate);
        driver.reopen = reopen;
    }

    fn contents(&self) -> Contents {
        self.0.borrow().model.contents().clone()
    }

    fn fork(model: &ModelPort) -> Self {
        Self(Rc::new(RefCell::new(Driver {
            model: model.clone(),
            ..Driver::default()
        })))
    }

    fn counts(&self) -> (u64, u64) {
        let driver = self.0.borrow();
        (driver.loads, driver.commits)
    }
}

impl Port for DrivenPort {
    type Error = StoreFailure;

    fn load(&mut self) -> Result<(Stored, bool), StoreFailure> {
        let mut driver = self.0.borrow_mut();
        driver.loads += 1;
        let reopening = match &mut driver.edit_trace {
            Some(trace) => match trace.steps.pop_front() {
                Some(EditStep::Load(reopening)) => reopening,
                step => panic!("unexpected load between edit attempts, expected {step:?}"),
            },
            None => std::mem::take(&mut driver.reopen),
        };
        match reopening {
            Reopening::Succeeds => driver.model.load(),
            Reopening::LoadFails => Err(StoreFailure::Injected),
            Reopening::CertResultLost => {
                // Conservatively ask the owner to make the loaded image durable.
                driver.model.choose_fate(Fate::NotAppliedLost);
                driver.model.load().map(|(stored, _)| (stored, false))
            }
        }
    }

    fn commit(&mut self, batch: &Batch) -> Commit<StoreFailure> {
        let mut driver = self.0.borrow_mut();
        driver.commits += 1;
        if let Some(trace) = &mut driver.edit_trace {
            assert!(
                batch.strict,
                "edit and certification batches must be strict"
            );
            assert!(
                batch.pending.is_empty()
                    && batch.kept.is_empty()
                    && batch.position.is_none()
                    && batch.confirmed == Default::default(),
                "a numbered write, dismissal or install reached the port during an edit"
            );
            let fate = match trace.steps.pop_front() {
                Some(EditStep::Edit(fate)) => {
                    assert_eq!(
                        batch.device_only, trace.edits,
                        "each attempt must carry the original ordered edits in one batch"
                    );
                    fate
                }
                Some(EditStep::Certify(fate)) => {
                    assert!(
                        batch.device_only.is_empty(),
                        "certify before attempting the edit again"
                    );
                    fate
                }
                step => panic!("unexpected commit during edit, expected {step:?}"),
            };
            driver.model.choose_fate(fate);
        }
        driver.model.commit(batch)
    }
}

type Host = Session<ReferenceClient, DrivenPort>;

fn open(port: &DrivenPort) -> Host {
    open_as(port, INSTALLATION)
}

fn open_as(port: &DrivenPort, installation: [u8; 16]) -> Host {
    let mut host = Host::open(port.clone(), INCARNATION, installation, LIMITS);
    assert_eq!(host.certify(), Availability::Ready);
    host
}

fn reopening_failure(reopening: Reopening) -> Failure<StoreFailure> {
    match reopening {
        Reopening::LoadFails => Failure::Load(StoreFailure::Injected),
        Reopening::CertResultLost => Failure::Certify(CallError::Unknown {
            number: None,
            key: None,
        }),
        Reopening::Succeeds => unreachable!("the scheduled reopening succeeded"),
    }
}

fn failed_opening(reopening: Reopening) -> Availability<StoreFailure> {
    Availability::Failed(reopening_failure(reopening).into())
}

const COMMIT_FAILURE: Failure<StoreFailure> =
    Failure::Commit(CallError::Store(StoreFailure::Injected));

// Seed: report Saved on an unknown write without taking the fenced owner apart.
#[test]
fn write_settles_against_every_fate_and_reopening() {
    for fate in FATES {
        for reopening in REOPENINGS {
            let port = DrivenPort::default();
            let mut host = open(&port);
            let before = port.counts();
            let revision = host.revision();
            port.choose(fate, reopening);
            let mut answer = host.write(&add(), &[draft(1)]);
            let reopened = port.counts().0 > before.0;
            assert_eq!(reopened, fate != Fate::Returned, "{fate:?} {reopening:?}");
            if fate != Fate::Returned && reopening != Reopening::Succeeds {
                assert_eq!(
                    host.availability(),
                    if fate == Fate::Failed {
                        failed_opening(reopening)
                    } else {
                        assert_eq!(answer, Written::Unsettled { number: 1 });
                        Availability::Unsettled
                    },
                    "{fate:?} {reopening:?}"
                );
                assert_eq!(host.window(), None);
                assert_eq!(host.writes(), None);
                assert_eq!(host.poll(handle(1)), None);
                assert_eq!(host.waiting(), None);
                assert_eq!(host.request(), None);
                let counts = port.counts();
                assert_eq!(
                    host.write(&add(), &[draft(2)]),
                    Written::Unavailable(host.availability())
                );
                assert_eq!(port.counts(), counts);
                assert_eq!(host.recover(), Availability::Ready);
                if fate != Fate::Failed {
                    let Some(Settlement::Write(settled)) = host.settled() else {
                        panic!("the pending write must settle");
                    };
                    answer = settled.clone();
                }
            }
            let contents = port.contents();
            let saved = matches!(fate, Fate::Returned | Fate::AppliedLost);
            assert_eq!(contents.stored.last_saved(), u64::from(saved));
            assert_eq!(
                contents.device_only.get(b"draft".as_slice()),
                saved.then_some(&vec![1])
            );
            assert_eq!(host.availability(), Availability::Ready);
            match fate {
                Fate::Returned => assert!(
                    matches!(answer, Written::Saved { handle: h, key: Some(_) } if h == handle(1))
                ),
                Fate::AppliedLost => assert_eq!(
                    answer,
                    Written::Saved {
                        handle: handle(1),
                        key: Some(wire::note_key(&INSTALLATION, 1)),
                    }
                ),
                Fate::NotAppliedLost => assert_eq!(answer, Written::NotApplied),
                Fate::Failed => assert_eq!(answer, Written::StoreFailed(COMMIT_FAILURE)),
                Fate::Busy => unreachable!("this road uses the original fates"),
            }
            assert!(host.revision() > revision);
            assert_reads(&host, &contents.stored);
        }
    }
}

#[test]
fn lost_add_returns_its_issued_key() {
    let port = DrivenPort::default();
    let mut host = open(&port);
    port.choose(Fate::AppliedLost, Reopening::Succeeds);
    assert_eq!(
        host.write(&add(), &[]),
        Written::Saved {
            handle: handle(1),
            key: Some(wire::note_key(&INSTALLATION, 1)),
        }
    );
}

#[derive(Clone, Copy, Debug)]
enum EditStep {
    Edit(Fate),
    Load(Reopening),
    Certify(Fate),
}

type Attempt = (Fate, Reopening);
const RETURNED: Attempt = (Fate::Returned, Reopening::Succeeds);

#[derive(Debug)]
struct EditTrace {
    steps: VecDeque<EditStep>,
    edits: [Edit; 4],
}

fn ordered_edits(value: u8) -> [Edit; 4] {
    [
        draft(value ^ 0x80),
        Edit {
            key: b"remove".to_vec(),
            value: Some(vec![value]),
        },
        draft(value),
        Edit {
            key: b"remove".to_vec(),
            value: None,
        },
    ]
}

fn fold_edits(mut rows: Rows, edits: &[Edit]) -> Rows {
    for Edit { key, value } in edits {
        match value {
            Some(value) => rows.insert(key.clone(), value.clone()),
            None => rows.remove(key),
        };
    }
    rows
}

fn is_lost(fate: Fate) -> bool {
    matches!(fate, Fate::AppliedLost | Fate::NotAppliedLost)
}

fn check_edit_attempts(
    host: &mut Host,
    port: &DrivenPort,
    edits: &[Edit; 4],
    attempts: &[Attempt],
) {
    let mut steps = VecDeque::new();
    let mut durable = port.0.borrow().model.durable();
    let first = attempts[0].0;
    let mut pauses = Vec::new();
    for (i, &(fate, reopening)) in attempts.iter().enumerate() {
        steps.push_back(EditStep::Edit(fate));
        if fate == Fate::Returned {
            continue;
        }
        if i > 0 {
            pauses.push((steps.len(), Availability::Unsettled));
        }
        if reopening != Reopening::Succeeds {
            steps.push_back(EditStep::Load(reopening));
            if reopening == Reopening::CertResultLost {
                steps.push_back(EditStep::Certify(Fate::NotAppliedLost));
            }
            let state = if first == Fate::Failed {
                failed_opening(reopening)
            } else {
                Availability::Unsettled
            };
            pauses.push((steps.len(), state));
        }
        steps.push_back(EditStep::Load(Reopening::Succeeds));
        if !durable || fate == Fate::AppliedLost {
            steps.push_back(EditStep::Certify(Fate::Returned));
        }
        durable = true;
    }
    let before = port.contents().device_only;
    let expected_rows = if first == Fate::Failed {
        before
    } else {
        fold_edits(before, edits)
    };
    let total_steps = steps.len();
    assert!(port
        .0
        .borrow_mut()
        .edit_trace
        .replace(EditTrace {
            steps,
            edits: edits.clone()
        })
        .is_none());
    let previous_settlement = host.settled().cloned();
    let answer = host.edit(edits);
    let expected = match (first, pauses.is_empty()) {
        (Fate::Failed, _) => Edited::StoreFailed(COMMIT_FAILURE),
        (_, true) => Edited::Edited,
        (_, false) => Edited::Unsettled,
    };
    assert_eq!(answer, expected, "{attempts:?}");
    for (consumed, state) in &pauses {
        assert_eq!(host.availability(), *state, "{attempts:?}");
        assert_eq!(
            port.0.borrow().edit_trace.as_ref().unwrap().steps.len(),
            total_steps - consumed,
            "a call took more than its scheduled recovery round: {attempts:?}"
        );
        assert_eq!(host.window(), None);
        assert_eq!(host.request(), None);
        let before = port.counts();
        assert_eq!(host.write(&add(), &[]), Written::Unavailable(state.clone()));
        assert_eq!(host.edit(&[draft(0)]), Edited::Unavailable(state.clone()));
        assert_eq!(port.counts(), before);
        host.recover();
    }
    if is_lost(first) && !pauses.is_empty() {
        assert_eq!(host.settled(), Some(&Settlement::Edit(Edited::Edited)));
    } else {
        assert_eq!(host.settled(), previous_settlement.as_ref());
    }
    let remaining = port.0.borrow_mut().edit_trace.take().unwrap().steps;
    assert!(
        remaining.is_empty(),
        "missing edit or certification attempt: {remaining:?}"
    );
    assert_eq!(host.availability(), Availability::Ready);
    assert_eq!(port.contents().device_only, expected_rows, "{attempts:?}");
}

// Seed: report Edited after certification, before replaying the original batch.
#[test]
fn a_lost_edit_commits_again_after_certification() {
    let port = DrivenPort::default();
    let mut host = open(&port);
    check_edit_attempts(
        &mut host,
        &port,
        &ordered_edits(1),
        &[
            (Fate::NotAppliedLost, Reopening::Succeeds),
            (Fate::Returned, Reopening::Succeeds),
        ],
    );
}

// Seed: admit a write (or a separate edit) after reopening and before replaying.
#[test]
fn a_lost_edit_excludes_intervening_writes_and_edits() {
    let port = DrivenPort::default();
    let mut host = open(&port);
    check_edit_attempts(
        &mut host,
        &port,
        &ordered_edits(1),
        &[(Fate::AppliedLost, Reopening::Succeeds), RETURNED],
    );
    check_edit_attempts(
        &mut host,
        &port,
        &ordered_edits(2),
        &[
            (Fate::AppliedLost, Reopening::LoadFails),
            (Fate::NotAppliedLost, Reopening::CertResultLost),
            (Fate::Returned, Reopening::Succeeds),
        ],
    );
}

// Seed: replay a batch whose first commit returned.
#[test]
fn a_returned_edit_commits_only_once() {
    let port = DrivenPort::default();
    let mut host = open(&port);
    check_edit_attempts(
        &mut host,
        &port,
        &ordered_edits(3),
        &[(Fate::Returned, Reopening::Succeeds)],
    );
}

#[test]
fn repeated_recovery_failures_keep_the_original_edits() {
    let port = DrivenPort::default();
    let mut host = open(&port);
    let initial = port.counts();
    let expected = fold_edits(port.contents().device_only, &ordered_edits(4));
    port.choose(Fate::NotAppliedLost, Reopening::LoadFails);
    assert_eq!(host.edit(&ordered_edits(4)), Edited::Unsettled);
    assert_eq!(port.counts(), (initial.0 + 1, initial.1 + 1));

    for (loads, commits, reopening) in [
        (2, 1, Reopening::LoadFails),
        (3, 2, Reopening::CertResultLost),
    ] {
        port.choose(Fate::Returned, reopening);
        assert_eq!(host.recover(), Availability::Unsettled);
        assert!(host.settled().is_none());
        assert_eq!(port.counts(), (initial.0 + loads, initial.1 + commits));
    }
    assert_eq!(host.recover(), Availability::Ready);
    assert_eq!(host.settled(), Some(&Settlement::Edit(Edited::Edited)));
    assert_eq!(port.counts(), (initial.0 + 4, initial.1 + 3));
    assert_eq!(port.contents().device_only, expected);
}

struct ReplyStep {
    packet: Vec<u8>,
    response: Response,
}

#[test]
fn reason_zero_survives_relaunch_and_can_be_dismissed() {
    let open =
        |port| Owner::<ReferenceClient, _>::open(port, INCARNATION, INSTALLATION, LIMITS).unwrap();
    let mut owner = open(ModelPort::new(LIMITS, usize::MAX));
    assert_eq!(owner.certify(), Ok(0));
    let intent = add();
    let (key, operation) = caller_operation(&intent);
    let handle = owner.act(&intent, &[]).unwrap().0;
    let pending = [exact_sync_api::ViewRow {
        key: key.unwrap(),
        row: wire::encode_row(b"first", b""),
        pending: true,
    }];
    assert_eq!(owner.window().unwrap(), pending);
    let request = owner.request().unwrap();
    assert_eq!(
        owner.install(&request),
        Err(CallError::Refused(exact_sync_api::NotInstalled::NotAReply))
    );

    let mut server = server().with_refused_operation(operation.clone(), 0);
    let reply = server.request(&request);
    server.restart();
    assert_eq!(server.request(&request), reply);

    let mut owner = open(owner.into_port());
    assert_eq!(owner.first_view().unwrap(), pending);
    assert_eq!(owner.certify(), Ok(1));
    assert_eq!(owner.install(&reply), Ok(()));
    assert_eq!(
        owner.install(&reply),
        Err(CallError::Refused(exact_sync_api::NotInstalled::NothingNew))
    );
    assert!(owner.window().unwrap().is_empty());
    assert!(owner
        .fork()
        .into_port()
        .contents()
        .stored
        .confirmed
        .is_empty());
    assert_eq!(owner.poll(handle), Ok(Poll::Refused(0)));
    let kept = [exact_sync_api::Write {
        handle,
        refused: Some(0),
        operation,
    }];
    assert_eq!(owner.writes().unwrap(), kept);

    let mut owner = open(owner.into_port());
    assert!(
        owner.first_view().unwrap().is_empty(),
        "the first view after reopening must exclude the kept refusal"
    );
    assert_eq!(owner.certify(), Ok(1));
    assert_eq!(owner.writes().unwrap(), kept);
    assert_eq!(owner.dismiss(handle, &[]), Ok(()));
    assert_eq!(owner.poll(handle), Ok(Poll::Settled));
    assert!(owner.writes().unwrap().is_empty());

    let mut owner = open(owner.into_port());
    assert!(owner.first_view().unwrap().is_empty());
    assert_eq!(owner.certify(), Ok(1));
    assert!(owner.writes().unwrap().is_empty());
}

#[test]
fn a_kept_title_refusal_does_not_reserve_the_add_key() {
    let mut host = open(&DrivenPort::default());
    let mut server = server();
    let key = b"k".to_vec();
    let long_title = Intent::Add {
        key: key.clone(),
        title: vec![b't'; 65],
    };
    let (_, operation) = caller_operation(&long_title);
    let kept = [exact_sync_api::Write {
        handle: handle(1),
        refused: Some(1),
        operation,
    }];
    assert_eq!(
        host.write(&long_title, &[]),
        Written::Saved {
            handle: handle(1),
            key: Some(key.clone())
        }
    );
    let reply = server.request(&host.request().unwrap());
    assert_eq!(host.install(&reply), Installed::Installed);
    assert_eq!(host.writes().unwrap(), kept);
    assert!(host.window().unwrap().is_empty());

    let valid = Intent::Add {
        key: key.clone(),
        title: b"valid".to_vec(),
    };
    assert_eq!(
        host.write(&valid, &[]),
        Written::Saved {
            handle: handle(2),
            key: Some(key.clone())
        }
    );
    let reply = server.request(&host.request().unwrap());
    assert_eq!(host.install(&reply), Installed::Installed);
    assert_eq!(host.poll(handle(2)), Some(Ok(Poll::Settled)));
    let confirmed = [exact_sync_api::ViewRow {
        key,
        row: wire::encode_row(b"valid", b""),
        pending: false,
    }];
    assert_eq!(host.window().unwrap(), confirmed);
    assert_eq!(host.writes().unwrap(), kept);
    assert_eq!(host.dismiss(handle(1), &[]), Dismissed::Dismissed);
    assert!(host.writes().unwrap().is_empty());
    assert_eq!(host.window().unwrap(), confirmed);
}

fn matrix_fixture() -> (ModelPort, [ReplyStep; 3]) {
    let mut owner = Owner::<ReferenceClient, _>::open(
        ModelPort::new(LIMITS, usize::MAX),
        INCARNATION,
        INSTALLATION,
        LIMITS,
    )
    .unwrap();
    assert_eq!(owner.certify(), Ok(0));
    let fixture_edits = [
        draft(0),
        Edit {
            key: b"remove".to_vec(),
            value: Some(vec![0]),
        },
        Edit {
            key: b"untouched".to_vec(),
            value: Some(vec![1]),
        },
    ];
    owner.edit(&fixture_edits).unwrap();
    let mut server = server();
    let anchor = wire::encode_op(0, MATRIX_KEY, Some(b"original")).unwrap();
    assert_eq!(server.other(&anchor), [1]);
    for n in 1..=3 {
        assert_eq!(
            owner.act(&refused_add(n), &[]),
            Ok((handle(n), Some(wire::note_key(&INSTALLATION, n))))
        );
    }
    let packet = server.request(&owner.request().unwrap());
    owner.install(&packet).unwrap();
    assert_eq!(
        owner.act(&refused_add(4), &[]),
        Ok((handle(4), Some(wire::note_key(&INSTALLATION, 4))))
    );
    let request = owner.request().unwrap();
    let replies = std::array::from_fn(|step| {
        let key = format!("other-{step}");
        let operation = wire::encode_op(0, key.as_bytes(), Some(b"from another writer")).unwrap();
        assert_eq!(server.other(&operation), [1]);
        let packet = server.request(&request);
        let Reply::Response(response) = wire::decode_reply(&packet, LIMITS.rows, LIMITS.kept)
        else {
            panic!("the reference server must answer with a readable response");
        };
        assert_eq!(response.frontier, 4);
        ReplyStep { packet, response }
    });
    let model = owner.into_port();
    let initial = model.contents();
    assert_eq!(initial.stored.last_saved(), 4);
    assert_eq!(initial.stored.frontier(), 3);
    assert_eq!(initial.stored.position, 4);
    assert_eq!(initial.device_only, fold_edits(Rows::new(), &fixture_edits));
    assert_eq!(
        initial.stored.confirmed,
        [(MATRIX_KEY.to_vec(), wire::encode_row(b"original", b""))].into()
    );
    assert_eq!(
        initial.stored.pending,
        [(4, caller_operation(&refused_add(4)).1)].into()
    );
    assert_eq!(
        initial.stored.kept,
        (1..=3)
            .map(|n| (
                n,
                exact_sync_api::Kept {
                    reason: 1,
                    operation: caller_operation(&refused_add(n)).1,
                }
            ))
            .collect()
    );
    (model, replies)
}

const MATRIX_KEY: &[u8] = b"matrix-row";

#[derive(Clone, Copy, Debug)]
enum WriteKind {
    Add,
    Replace,
    Remove,
}

impl WriteKind {
    fn intent(self, step: usize) -> Intent {
        match self {
            Self::Add => Intent::Add {
                key: format!("new-row-{step}").into_bytes(),
                title: format!("add-{step}").into_bytes(),
            },
            Self::Replace => Intent::Replace {
                key: MATRIX_KEY.to_vec(),
                title: format!("replace-{step}").into_bytes(),
            },
            Self::Remove => Intent::Remove {
                key: MATRIX_KEY.to_vec(),
            },
        }
    }
}

fn two_edits(step: usize) -> [Edit; 2] {
    let value = u8::try_from(step + 1).unwrap();
    [
        draft(value),
        Edit {
            key: b"second-draft".to_vec(),
            value: Some(vec![value ^ 0x80]),
        },
    ]
}

fn check_foreign_dismiss(host: &mut Host, port: &DrivenPort, step: usize) {
    let number = step as u64 + 1;
    let foreign = Handle {
        installation: OTHER_INSTALLATION,
        number,
    };
    let before = port.contents();
    assert!(before.stored.kept.contains_key(&number));
    let counts = port.counts();
    let revision = host.revision();
    assert_eq!(host.dismiss(foreign, &two_edits(step)), Dismissed::NotKept);
    assert_eq!(port.counts(), counts);
    assert_eq!(port.contents(), before);
    assert_eq!(host.revision(), revision);
}

#[derive(Clone, Copy, Debug)]
enum Call {
    Write(WriteKind),
    Dismiss,
    Install,
}

const CALLS: [Call; 5] = [
    Call::Write(WriteKind::Add),
    Call::Write(WriteKind::Replace),
    Call::Write(WriteKind::Remove),
    Call::Dismiss,
    Call::Install,
];

#[derive(Clone, Copy, Debug)]
struct CollectionChoice {
    call: Call,
    fate: Fate,
    reopening: Reopening,
}

#[derive(Debug, PartialEq, Eq)]
enum Answer {
    Write(Written<StoreFailure>),
    Dismiss(Dismissed<StoreFailure>),
    Install(Installed<StoreFailure>),
}

impl CollectionChoice {
    fn invoke(
        self,
        host: &mut Host,
        port: &DrivenPort,
        step: usize,
        reply: &ReplyStep,
        intent: Option<&Intent>,
        edits: &[Edit],
    ) -> Answer {
        let before = port.counts();
        let durable = port.0.borrow().model.durable();
        let next = port.0.borrow().model.contents().stored.last_saved() + 1;
        let previous_settlement = host.settled().cloned();
        let revision = host.revision();
        port.choose(self.fate, self.reopening);
        let answer = match self.call {
            Call::Write(_) => Answer::Write(host.write(intent.unwrap(), edits)),
            Call::Dismiss => Answer::Dismiss(host.dismiss(handle(step as u64 + 1), edits)),
            Call::Install => Answer::Install(host.install(&reply.packet)),
        };
        let after = port.counts();
        assert!(host.revision() > revision, "{self:?} at {step}");
        assert_eq!(
            after.0 - before.0,
            u64::from(self.fate != Fate::Returned),
            "{self:?} at {step}"
        );
        let certifies = self.fate != Fate::Returned
            && match self.reopening {
                Reopening::LoadFails => false,
                Reopening::CertResultLost => true,
                Reopening::Succeeds => !durable || self.fate == Fate::AppliedLost,
            };
        assert_eq!(
            after.1 - before.1,
            1 + u64::from(certifies),
            "{self:?} at {step}"
        );
        if self.fate == Fate::Returned || self.reopening == Reopening::Succeeds {
            assert_eq!(
                host.availability(),
                Availability::Ready,
                "{self:?} at {step}"
            );
            return answer;
        }

        let availability = if self.fate == Fate::Failed {
            failed_opening(self.reopening)
        } else {
            Availability::Unsettled
        };
        assert_eq!(host.availability(), availability, "{self:?} at {step}");
        assert_eq!(host.window(), None);
        assert_eq!(host.writes(), None);
        assert_eq!(host.waiting(), None);
        assert_eq!(host.poll(handle(next)), None);
        assert_eq!(host.request(), None);
        let blocked = port.counts();
        assert_eq!(
            host.write(&add(), edits),
            Written::Unavailable(availability.clone())
        );
        assert_eq!(
            host.dismiss(handle(1), edits),
            Dismissed::Unavailable(availability.clone())
        );
        assert_eq!(host.edit(edits), Edited::Unavailable(availability.clone()));
        assert_eq!(
            host.install(&reply.packet),
            Installed::Unavailable(availability.clone())
        );
        assert_eq!(port.counts(), blocked);
        if self.fate == Fate::Failed {
            assert_eq!(host.settled(), previous_settlement.as_ref());
            assert_eq!(host.recover(), Availability::Ready);
            assert_eq!(host.settled(), previous_settlement.as_ref());
            return answer;
        }
        assert!(host.settled().is_none());
        assert_eq!(host.recover(), Availability::Ready);
        match answer {
            Answer::Write(Written::Unsettled { number }) => {
                assert_eq!(number, next);
                let Some(Settlement::Write(answer)) = host.settled() else {
                    panic!("a deferred write must settle: {self:?} at {step}");
                };
                Answer::Write(answer.clone())
            }
            Answer::Dismiss(Dismissed::Unsettled) => {
                let Some(Settlement::Dismiss(answer)) = host.settled() else {
                    panic!("a deferred dismissal must settle: {self:?} at {step}");
                };
                Answer::Dismiss(answer.clone())
            }
            Answer::Install(Installed::Unsettled) => {
                assert!(host.settled().is_none());
                Answer::Install(Installed::Reopened)
            }
            other => panic!("expected an unsettled answer: {self:?} at {step}: {other:?}"),
        }
    }

    fn check(
        self,
        host: &mut Host,
        port: &DrivenPort,
        step: usize,
        reply: &ReplyStep,
        saved: &mut BTreeSet<u64>,
    ) {
        let Contents {
            stored: mut expected,
            device_only,
        } = port.contents();
        let intent = match self.call {
            Call::Write(kind) => Some(kind.intent(step)),
            _ => None,
        };
        let edits = two_edits(step);
        let answer = self.invoke(host, port, step, reply, intent.as_ref(), &edits);
        let applied = matches!(self.fate, Fate::Returned | Fate::AppliedLost);
        let expected_drafts = if applied && !matches!(self.call, Call::Install) {
            fold_edits(device_only, &edits)
        } else {
            device_only
        };
        match self.call {
            Call::Write(_) => {
                if applied {
                    let Answer::Write(Written::Saved { handle: h, key }) = answer else {
                        panic!(
                            "saved store batch owes a saved answer: {self:?} at {step}: {answer:?}"
                        );
                    };
                    let n = expected.last_saved() + 1;
                    assert_eq!(h, handle(n));
                    assert!(saved.insert(n), "action number {n} was saved twice");
                    let (issued, bytes) = caller_operation(intent.as_ref().unwrap());
                    assert_eq!(key, issued);
                    expected.pending.insert(n, bytes);
                    expected.head.as_mut().unwrap().last_saved = n;
                } else {
                    let result = match self.fate {
                        Fate::Failed => Written::StoreFailed(COMMIT_FAILURE),
                        _ => Written::NotApplied,
                    };
                    assert_eq!(answer, Answer::Write(result), "{self:?} at {step}");
                }
            }
            Call::Dismiss => {
                let number = step as u64 + 1;
                let result = match self.fate {
                    Fate::Returned | Fate::AppliedLost => {
                        assert!(expected.kept.remove(&number).is_some());
                        Dismissed::Dismissed
                    }
                    Fate::NotAppliedLost => Dismissed::NotApplied,
                    Fate::Failed => Dismissed::StoreFailed(COMMIT_FAILURE),
                    Fate::Busy => unreachable!("this road uses the original fates"),
                };
                assert_eq!(answer, Answer::Dismiss(result), "{self:?} at {step}");
            }
            Call::Install => {
                let result = match self.fate {
                    Fate::Returned => Installed::Installed,
                    Fate::Failed => Installed::StoreFailed(COMMIT_FAILURE),
                    Fate::Busy => unreachable!("this road uses the original fates"),
                    Fate::AppliedLost | Fate::NotAppliedLost => Installed::Reopened,
                };
                assert_eq!(answer, Answer::Install(result), "{self:?} at {step}");
                if applied {
                    let response = &reply.response;
                    expected.position = response.position;
                    expected.confirmed = rows_after(&expected.confirmed, response);
                    if expected.frontier() < response.frontier {
                        let operation = caller_operation(&refused_add(4)).1;
                        assert_eq!(expected.pending.remove(&4), Some(operation.clone()));
                        expected.kept.insert(
                            4,
                            exact_sync_api::Kept {
                                reason: 1,
                                operation,
                            },
                        );
                        // The reply that retires number 4 keeps its refusal and commits strictly.
                        let head = expected.head.as_mut().unwrap();
                        head.frontier = response.frontier;
                        head.strict_frontier = response.frontier;
                        head.frontier_chain = response.chain;
                    }
                }
            }
        }
        let after = port.contents();
        assert_eq!(after.stored, expected, "{self:?} at {step}");
        assert_eq!(after.device_only, expected_drafts, "{self:?} at {step}");
        assert_reads(host, &expected);
    }
}

#[derive(Clone, Copy)]
enum Choice {
    Collection(CollectionChoice),
    ForeignDismiss,
    Edit {
        first: Attempt,
        retry: Option<Attempt>,
    },
}

fn choices() -> Vec<Choice> {
    let mut choices: Vec<_> = CALLS
        .into_iter()
        .flat_map(|call| {
            FATES.into_iter().flat_map(move |fate| {
                REOPENINGS.into_iter().map(move |reopening| {
                    Choice::Collection(CollectionChoice {
                        call,
                        fate,
                        reopening,
                    })
                })
            })
        })
        .collect();
    choices.push(Choice::ForeignDismiss);
    let attempts = FATES.into_iter().flat_map(|fate| {
        REOPENINGS.into_iter().filter_map(move |reopening| {
            (fate != Fate::Returned || reopening == Reopening::Succeeds)
                .then_some((fate, reopening))
        })
    });
    for first in attempts.clone() {
        if is_lost(first.0) {
            for retry in attempts.clone() {
                choices.push(Choice::Edit {
                    first,
                    retry: Some(retry),
                });
            }
        } else {
            choices.push(Choice::Edit { first, retry: None });
        }
    }
    assert_eq!(choices.len(), 125);
    choices
}

fn check_sequence(model: &ModelPort, replies: &[ReplyStep], choices: &[Choice]) {
    let port = DrivenPort::fork(model);
    let mut host = open(&port);
    let mut saved = BTreeSet::new();
    for (step, &choice) in choices.iter().enumerate() {
        match choice {
            Choice::Collection(choice) => {
                choice.check(&mut host, &port, step, &replies[step], &mut saved)
            }
            Choice::ForeignDismiss => check_foreign_dismiss(&mut host, &port, step),
            Choice::Edit { first, retry } => {
                let mut expected = port.contents().stored;
                let head = expected.head.as_mut().unwrap();
                head.strict_frontier = head.frontier;
                let attempts = [first, retry.unwrap_or(RETURNED), RETURNED];
                let n = retry.map_or(1, |retry| 2 + usize::from(retry.0 != Fate::Returned));
                check_edit_attempts(
                    &mut host,
                    &port,
                    &ordered_edits(step as u8 + 1),
                    &attempts[..n],
                );
                assert_eq!(port.contents().stored, expected);
                assert_reads(&host, &expected);
            }
        }
    }
}

#[test]
fn every_one_and_two_call_sequence() {
    let (model, replies) = matrix_fixture();
    let choices = choices();
    let mut singles = 0;
    let mut pairs = 0;
    for &first in &choices {
        check_sequence(&model, &replies, &[first]);
        singles += 1;
        for &second in &choices {
            check_sequence(&model, &replies, &[first, second]);
            pairs += 1;
        }
    }
    assert_eq!((singles, pairs), (125, 15_625));
    println!(
        "{singles} one-call and {pairs} two-call sequences, {} calls",
        singles + 2 * pairs
    );
}

#[test]
#[ignore = "hourly release enumeration"]
fn hourly_session_three_call_sequences() {
    let started = Instant::now();
    let (model, replies) = matrix_fixture();
    let choices = choices();
    let mut triples = 0;
    for &first in &choices {
        for &second in &choices {
            for &third in &choices {
                check_sequence(&model, &replies, &[first, second, third]);
                triples += 1;
            }
        }
    }
    assert_eq!(triples, 1_953_125);
    println!(
        "{triples} three-call sequences, {} calls, {:.3} seconds",
        3 * triples,
        started.elapsed().as_secs_f64()
    );
}

// Seed: compare the certified number with > instead of >=.
#[test]
fn certified_number_equal_to_issued_number_settles_as_saved() {
    let port = DrivenPort::default();
    let mut host = open(&port);
    port.choose(Fate::AppliedLost, Reopening::LoadFails);
    assert_eq!(host.write(&add(), &[]), Written::Unsettled { number: 1 });
    assert_eq!(host.recover(), Availability::Ready);
    assert_eq!(port.contents().stored.last_saved(), 1);
    assert_eq!(
        host.settled(),
        Some(&Settlement::Write(Written::Saved {
            handle: handle(1),
            key: Some(wire::note_key(&INSTALLATION, 1)),
        }))
    );
}

// Seed: return StoreFailed while keeping the old owner.
#[test]
fn definitely_failed_write_discards_the_fenced_owner() {
    let port = DrivenPort::default();
    let mut host = open(&port);
    let loads = port.counts().0;
    port.choose(Fate::Failed, Reopening::Succeeds);
    assert_eq!(
        host.write(&add(), &[draft(1)]),
        Written::StoreFailed(COMMIT_FAILURE)
    );
    assert_eq!(port.counts().0, loads + 1);
    assert!(port.contents().device_only.is_empty());
    assert!(host.window().unwrap().is_empty());
    assert!(matches!(host.write(&add(), &[]), Written::Saved { handle: h, .. } if h == handle(1)));
}

// Seed: report Saved for a write presented to the session without authority.
#[test]
fn unsettled_session_cannot_serve_a_write() {
    let port = DrivenPort::default();
    let mut host = open(&port);
    port.choose(Fate::NotAppliedLost, Reopening::CertResultLost);
    assert_eq!(host.write(&add(), &[]), Written::Unsettled { number: 1 });
    let counts = port.counts();
    assert_eq!(
        host.write(&add(), &[draft(1)]),
        Written::Unavailable(Availability::Unsettled)
    );
    assert_eq!(port.counts(), counts);
    assert!(port.contents().device_only.is_empty());
    assert_eq!(host.recover(), Availability::Ready);
    assert_eq!(
        host.settled(),
        Some(&Settlement::Write(Written::NotApplied))
    );
}

// Seed: reopen implicitly to admit a second write before explicit recovery.
#[test]
fn the_next_write_cannot_take_the_number_before_the_first_settles() {
    let port = DrivenPort::default();
    let mut host = open(&port);
    port.choose(Fate::AppliedLost, Reopening::LoadFails);
    assert_eq!(
        host.write(&add(), &[draft(1)]),
        Written::Unsettled { number: 1 }
    );
    assert!(port.0.borrow_mut().model.power_cut(0));
    let counts = port.counts();
    let next = Intent::Add {
        key: b"second-note".to_vec(),
        title: b"second".to_vec(),
    };
    assert_eq!(
        host.write(&next, &[draft(2)]),
        Written::Unavailable(Availability::Unsettled)
    );
    assert_eq!(port.counts(), counts);
    assert_eq!(host.recover(), Availability::Ready);
    assert_eq!(
        host.settled(),
        Some(&Settlement::Write(Written::NotApplied))
    );
    assert!(
        matches!(host.write(&next, &[draft(2)]), Written::Saved { handle: h, .. } if h == handle(1))
    );
    let contents = port.contents();
    assert_eq!(
        contents.device_only.get(b"draft".as_slice()),
        Some(&vec![2])
    );
    let (_, _, title) = wire::decode_op(&contents.stored.pending[&1]).unwrap();
    assert_eq!(title.as_deref(), Some(b"second".as_slice()));
}

// Seed: leave the stopped session's request enabled.
#[test]
fn wrong_peer_stops_requests_and_preserves_collection_access() {
    let port = DrivenPort::default();
    let mut host = open(&port);
    let mut wrong = Server::start(INCARNATION + 1, ServerLimits::V1, 0);
    let reply = wrong.request(&host.request().unwrap());
    let before = port.contents();
    let revision = host.revision();
    assert_eq!(host.install(&reply), Installed::RefusedByServer(2));
    assert_eq!(host.stopped(), Stopped::WrongPeer);
    assert_eq!(host.request(), None);
    assert!(host.revision() > revision);
    assert_eq!(port.contents(), before);
    assert_reads(&host, &before.stored);
    let intent = add();
    assert!(matches!(host.write(&intent, &[]), Written::Saved { .. }));
    let stored = port.contents().stored;
    assert_eq!(stored.pending, [(1, caller_operation(&intent).1)].into());
    assert_reads(&host, &stored);
    assert_eq!(host.recover(), Availability::Ready);
    assert_eq!(host.stopped(), Stopped::WrongPeer);
    assert_eq!(host.request(), None);
    assert_eq!(port.contents().stored, stored);
    assert_reads(&host, &stored);

    drop(host);
    let mut host = open(&port);
    assert_eq!(host.stopped(), Stopped::No);
    let packet = server().request(&host.request().unwrap());
    let Reply::Response(mut alternate) = wire::decode_reply(&packet, LIMITS.rows, LIMITS.kept)
    else {
        panic!("registered installation must get a reply");
    };
    alternate.incarnation += 1;
    assert_eq!(
        host.install(&wire::encode_response(&alternate)),
        Installed::WrongPeer
    );
    assert_eq!(host.stopped(), Stopped::WrongPeer);
    assert_eq!(host.request(), None);
    assert_eq!(port.contents().stored, stored);
    assert_reads(&host, &stored);
}

// Seed: skip raising the revision during reopening.
#[test]
fn reopening_publishes_changed_reads_at_a_new_revision() {
    let port = DrivenPort::default();
    let mut host = open(&port);
    port.choose(Fate::AppliedLost, Reopening::LoadFails);
    assert_eq!(host.write(&add(), &[]), Written::Unsettled { number: 1 });
    let revision = host.revision();
    let commits = port.counts().1;
    assert_eq!(host.waiting(), None);
    assert!(port.0.borrow_mut().model.flush());
    assert_eq!(host.recover(), Availability::Ready);
    assert_eq!(port.counts().1, commits);
    assert_eq!(host.waiting(), Some(1));
    assert_eq!(host.window().unwrap().len(), 1);
    assert!(host.revision() > revision);
}

// Seed: report Dismissed on every lost dismissal regardless of the recovered record.
#[test]
fn lost_dismissal_uses_the_certified_kept_refusal() {
    let (model, _) = matrix_fixture();
    for fate in [Fate::AppliedLost, Fate::NotAppliedLost] {
        let port = DrivenPort::fork(&model);
        let mut host = open(&port);
        assert_eq!(host.poll(handle(1)), Some(Ok(Poll::Refused(1))));
        port.choose(fate, Reopening::Succeeds);
        let answer = host.dismiss(handle(1), &[draft(1)]);
        let removed = !port.contents().stored.kept.contains_key(&1);
        assert_eq!(removed, fate == Fate::AppliedLost);
        assert_eq!(
            (answer, host.poll(handle(1))),
            if removed {
                (Dismissed::Dismissed, Some(Ok(Poll::Settled)))
            } else {
                (Dismissed::NotApplied, Some(Ok(Poll::Refused(1))))
            }
        );
    }
}

#[test]
fn copied_store_stops_requests_and_keeps_existing_state_available() {
    let port = DrivenPort::default();
    let mut original = open(&port);
    let copy_port = DrivenPort::fork(&port.0.borrow().model);
    let mut copied = open(&copy_port);
    assert!(matches!(original.write(&add(), &[]), Written::Saved { .. }));
    let reply = server().request(&original.request().unwrap());
    assert_eq!(copied.install(&reply), Installed::CopiedStore);
    assert_eq!(copied.stopped(), Stopped::CopiedStore);
    assert_eq!(copied.request(), None);
    assert!(copied.window().unwrap().is_empty());
    assert!(matches!(copied.write(&add(), &[]), Written::Saved { .. }));
    assert_eq!(copied.waiting(), Some(1));
    assert_reads(&copied, &copy_port.contents().stored);
}

#[test]
fn copied_store_mismatches_when_only_the_add_keys_differ() {
    for first in [0, 1] {
        let port = DrivenPort::default();
        let original = open(&port);
        let copy_port = DrivenPort::fork(&port.0.borrow().model);
        let mut hosts = [original, open(&copy_port)];
        let keys = [b"left".as_slice(), b"right".as_slice()];
        for (host, key) in hosts.iter_mut().zip(keys) {
            let intent = Intent::Add {
                key: key.to_vec(),
                title: b"same title".to_vec(),
            };
            assert_eq!(
                host.write(&intent, &[]),
                Written::Saved {
                    handle: handle(1),
                    key: Some(key.to_vec())
                }
            );
        }

        let mut server = server();
        let reply = server.request(&hosts[first].request().unwrap());
        assert_eq!(hosts[first].install(&reply), Installed::Installed);
        assert_eq!(hosts[first].poll(handle(1)), Some(Ok(Poll::Settled)));
        assert_eq!(
            hosts[first].window().unwrap(),
            [exact_sync_api::ViewRow {
                key: keys[first].to_vec(),
                row: wire::encode_row(b"same title", b""),
                pending: false,
            }]
        );

        let other = &mut hosts[1 - first];
        let reply = server.request(&other.request().unwrap());
        assert!(matches!(
            wire::decode_reply(&reply, LIMITS.rows, LIMITS.kept),
            Reply::Response(response) if response.kind == wire::MISMATCH
        ));
        assert_eq!(other.install(&reply), Installed::CopiedStore);
        assert_eq!(other.stopped(), Stopped::CopiedStore);
        assert_eq!(other.request(), None);
        assert_eq!(other.poll(handle(1)), Some(Ok(Poll::Pending)));
        assert_eq!(
            other.window().unwrap(),
            [exact_sync_api::ViewRow {
                key: keys[1 - first].to_vec(),
                row: wire::encode_row(b"same title", b""),
                pending: true,
            }]
        );
    }
}

#[test]
fn unchanged_replies_and_empty_edits_are_quiet() {
    let port = DrivenPort::default();
    let mut host = open(&port);
    port.choose(Fate::NotAppliedLost, Reopening::LoadFails);
    assert_eq!(host.write(&add(), &[]), Written::Unsettled { number: 1 });
    assert_eq!(host.recover(), Availability::Ready);
    let settled = host.settled().cloned();
    let counts = port.counts();
    let revision = host.revision();
    let answer = server().request(&host.request().unwrap());
    assert_eq!(host.install(&answer), Installed::NothingNew);
    assert_eq!(host.install(&[]), Installed::NotAReply);
    assert_eq!(host.install(&[3, 3]), Installed::RefusedByServer(3));
    assert_eq!(host.edit(&[]), Edited::Edited);
    assert_eq!(host.stopped(), Stopped::No);
    assert_eq!(host.settled(), settled.as_ref());
    assert_eq!(host.revision(), revision);
    assert_eq!(port.counts(), counts);
}

#[test]
fn lost_add_settlement_uses_the_existing_installation() {
    let port = DrivenPort::default();
    drop(open(&port));
    let mut host = open_as(&port, [2; 16]);
    port.choose(Fate::AppliedLost, Reopening::Succeeds);
    assert_eq!(
        host.write(&add(), &[]),
        Written::Saved {
            handle: handle(1),
            key: Some(wire::note_key(&INSTALLATION, 1)),
        }
    );
    assert_eq!(host.poll(handle(1)), Some(Ok(Poll::Pending)));
}

#[test]
fn refused_batch_leaves_the_owner_available() {
    let port = DrivenPort::fork(&ModelPort::new(LIMITS, 0));
    let mut host = open(&port);
    let revision = host.revision();
    let loads = port.counts().0;
    assert_eq!(host.write(&add(), &[draft(1)]), Written::TooLarge);
    assert_eq!(host.edit(&[draft(1)]), Edited::TooLarge);
    assert_eq!(host.revision(), revision);
    assert_eq!(port.counts().0, loads);
    assert_eq!(host.waiting(), Some(0));
    assert!(matches!(host.write(&add(), &[]), Written::Saved { handle: h, .. } if h == handle(1)));
}

#[path = "session/session_road.rs"]
mod road_driver;

mod road {
    use super::{
        road_driver::{road, road_masks, RoadStore, ROAD_END},
        Contents, DrivenPort, Instant,
    };

    impl RoadStore for DrivenPort {
        type Port = Self;

        fn port(&self) -> Self::Port {
            self.clone()
        }

        fn contents(&self) -> Contents {
            DrivenPort::contents(self)
        }
    }

    fn run(mask: u16, restart_before: Option<usize>) {
        road(
            [DrivenPort::default(), DrivenPort::default()],
            mask,
            restart_before,
        );
    }

    #[test]
    fn review_road_endpoint() {
        run(63, None);
    }

    #[test]
    fn two_sessions_converge_for_every_road_interleaving() {
        let mut interleavings = 0;
        for mask in road_masks() {
            run(mask, None);
            interleavings += 1;
        }
        assert_eq!(interleavings, 462);
        println!("{interleavings} road interleavings with no stop");
    }

    // Seed: discard the pending log from the image loaded during a reopening.
    #[test]
    #[ignore = "hourly release enumeration"]
    fn hourly_session_road_process_stops() {
        let started = Instant::now();
        let mut stopped_runs = 0;
        for mask in road_masks() {
            for restart_before in 1..ROAD_END {
                run(mask, Some(restart_before));
                stopped_runs += 1;
            }
        }
        assert_eq!(stopped_runs, 8_316);
        println!(
            "{stopped_runs} road runs with a process stop, {:.3} seconds",
            started.elapsed().as_secs_f64()
        );
    }
}

#[path = "session/session_review.rs"]
mod review;

#[path = "session/session_changed.rs"]
mod session_changed;

mod changed_checks {
    use super::{session_changed, DrivenPort, Fate, ModelPort, Reopening};

    #[derive(Clone)]
    struct ModelStore(DrivenPort);

    impl Default for ModelStore {
        fn default() -> Self {
            Self(DrivenPort::fork(&ModelPort::new(
                session_changed::CHECK_LIMITS,
                usize::MAX,
            )))
        }
    }

    impl super::road_driver::RoadStore for ModelStore {
        type Port = DrivenPort;

        fn port(&self) -> Self::Port {
            self.0.clone()
        }

        fn contents(&self) -> super::Contents {
            self.0.contents()
        }
    }

    impl session_changed::ChangedStore for ModelStore {
        fn lose_next(&self, fate: Fate) {
            self.0.choose(fate, Reopening::Succeeds);
        }
    }

    session_changed::changed_session_checks!(ModelStore);
}
