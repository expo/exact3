use exact_sync_api::{
    Batch, CallError, Commit, Core, Edit, Fork, Inadmissible, Intent, NotSaved, Owner, Port, Saved,
    Stored,
};
use exact_sync_client::ReferenceClient;

use crate::store::{Fate, ModelPort, StoreFailure};
use crate::world::transition::{judge_admission, judge_fate, judge_refused_owner};
use crate::world::Menu;

#[derive(Clone, Debug)]
struct ChangedPort {
    real: ModelPort,
    on_refused: Commit<StoreFailure>,
}

impl Port for ChangedPort {
    type Error = StoreFailure;

    fn load(&mut self) -> Result<(Stored, bool), Self::Error> {
        self.real.load()
    }

    fn commit(&mut self, batch: &Batch) -> Commit<Self::Error> {
        match self.real.commit(batch) {
            Commit::Refused => self.on_refused,
            real => real,
        }
    }
}

impl Fork for ChangedPort {
    fn fork(&self) -> Self {
        Self {
            real: self.real.fork(),
            on_refused: self.on_refused,
        }
    }
}

struct ChangedOwner(Owner<ReferenceClient, ChangedPort>);

impl ChangedOwner {
    fn act(
        &mut self,
        intent: &Intent,
        edits: &[Edit],
    ) -> Result<Saved, CallError<StoreFailure, NotSaved>> {
        // Exercise the real owner's fence or apply path while the underlying port refuses.
        let _ = self.0.act(intent, edits);
        Err(CallError::TooLarge)
    }
}

fn changed_owner(on_refused: Commit<StoreFailure>) -> ChangedOwner {
    let menu = Menu::small();
    let setup = menu.setup;
    let port = ChangedPort {
        real: ModelPort::new(setup.limits, 2),
        on_refused,
    };
    let mut owner = Owner::open(port, setup.incarnation, setup.installation, setup.limits).unwrap();
    assert_eq!(owner.certify(), Ok(0));
    ChangedOwner(owner)
}

fn oversize() -> [Edit; 1] {
    [Edit {
        key: vec![1],
        value: Some(vec![2, 3]),
    }]
}

fn judge_changed_owner(on_refused: Commit<StoreFailure>) -> super::super::Refusal {
    let mut changed = changed_owner(on_refused);
    let before = changed.0.fork();
    let answer = changed.act(
        &Intent::Add {
            key: b"a".to_vec(),
            title: b"x".to_vec(),
        },
        &oversize(),
    );
    let before_port = before.fork().into_port().real;
    let after_port = changed.0.fork().into_port().real;
    assert!(
        judge_fate(&before_port, &after_port, Fate::Returned, &answer)
            .unwrap()
            .unwrap()
            .refused
    );
    judge_refused_owner(&before, &changed.0).unwrap_err()
}

#[test]
fn refuses_owner_that_fences_after_too_large() {
    let error = judge_changed_owner(Commit::Failed(StoreFailure::Injected));
    assert_eq!(error.promise, "P10");
    assert!(error.detail.contains("fenced after too large"));
}

#[test]
fn refuses_owner_that_applies_its_copy_after_too_large() {
    let error = judge_changed_owner(Commit::Applied);
    assert_eq!(error.promise, "P2");
    assert!(error.detail.contains("changed the owner's form"));
}

#[test]
fn too_large_leaves_the_same_owner_ready_to_save() {
    let mut owner = changed_owner(Commit::Refused).0;
    let before = owner.fork();
    let intent = Intent::Add {
        key: b"a".to_vec(),
        title: b"x".to_vec(),
    };
    for _ in 0..2 {
        let answer = owner.act(&intent, &oversize());
        assert_eq!(answer, Err(CallError::TooLarge));
        let before_port = before.fork().into_port().real;
        let after_port = owner.fork().into_port().real;
        assert_eq!(after_port.history, before_port.history);
        judge_refused_owner(&before, &owner).unwrap();
    }
    assert_eq!(owner.act(&intent, &[]).unwrap().0.number, 1);
    assert_eq!(owner.certify(), Ok(1));
}

struct CallsPortBeforeAdmission(ModelPort);

impl CallsPortBeforeAdmission {
    fn act(&mut self, batch: &Batch) -> Result<Saved, CallError<StoreFailure, NotSaved>> {
        let before = self.0.contents().stored.clone();
        let _ = self.0.commit(batch);
        before
            .admit(batch, Menu::small().setup.limits)
            .map_err(CallError::InvalidBatch)?;
        unreachable!("the seed's batch is inadmissible")
    }
}

#[test]
fn counts_the_forbidden_port_call_of_a_changed_owner() {
    let owner = changed_owner(Commit::Refused).0;
    let before = owner.fork().into_port().real;
    let (mut batch, _) = ReferenceClient::act(
        &before.contents().stored,
        &Intent::Add {
            key: b"a".to_vec(),
            title: b"x".to_vec(),
        },
        &oversize(),
        Menu::small().setup.limits,
    )
    .unwrap();
    batch.strict = false;
    let mut changed = CallsPortBeforeAdmission(before.clone());
    let answer = changed.act(&batch);
    assert_eq!(
        answer,
        Err(CallError::InvalidBatch(Inadmissible::RelaxedDeviceEdits))
    );
    assert_eq!(changed.0.history, before.history);
    let error = judge_admission(&before, &changed.0, &answer, crate::judge::ACT_CALL).unwrap_err();
    assert_eq!(error.promise, "P2");
    assert!(error.detail.contains("reached the port; port calls: 1"));
}

#[test]
fn third_wide_calls_after_too_large_match_the_history_without_the_refusals() {
    use crate::world::{Event, World};

    let menu = Menu::named("third_wide");
    let oversize_act = Event::Act {
        intent: (menu.intents.len() - 1) as u8,
        fate: Fate::Returned,
    };
    let events = [
        Event::Open { durable: false },
        Event::Certify(Fate::Returned),
        oversize_act,
        Event::EditOversized,
        Event::Other(0),
        Event::Act {
            intent: 0,
            fate: Fate::Returned,
        },
        Event::Take,
        Event::Deliver(0),
        Event::Install {
            reply: 0,
            fate: Fate::Returned,
        },
        Event::DismissOversized(1),
        Event::Dismiss {
            number: 1,
            edit: true,
            fate: Fate::Returned,
        },
        Event::Act {
            intent: 0,
            fate: Fate::Returned,
        },
    ];
    let run = |omit_refusals| {
        let mut world = World::<ReferenceClient>::new(&menu);
        let mut log = Some(String::new());
        for event in events {
            if omit_refusals
                && (event == oversize_act
                    || matches!(event, Event::EditOversized | Event::DismissOversized(_)))
            {
                continue;
            }
            world = world
                .step(&menu, event, &mut log)
                .expect("call is enabled")
                .unwrap();
        }
        (world, log.unwrap())
    };
    let (after, log) = run(false);
    assert_eq!(log.matches("Err(TooLarge)").count(), 3, "{log}");
    let (control, _) = run(true);
    assert_eq!(after.owner_identity(), control.owner_identity());
    assert_eq!(after.port().history, control.port().history);
    assert_eq!(after.port().contents().stored.last_saved(), 2);
    assert!(after.port().contents().stored.kept.is_empty());
}
