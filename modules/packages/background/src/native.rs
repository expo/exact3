//! Session-scoped Rust door/host runtime for `@exact/background` (LLP 1209.003 D1/D2,
//! LLP 1192 D4, LLP 1172.008 E2/E3/E7/E9/E12).
//!
//! Never writes application storage directly; strictly coordinates OS-scheduled wakes
//! re-entering the LLP 1192 D4 store owner under a bounded headless budget, recording
//! `WakeOutcome::Unknown` on OS expiration and cancelling retired accounts on sign-out.

use crate::{
    validate_sync_registration, BackgroundError, SyncRegistration, TaskConstraints,
    MIN_SYNC_INTERVAL_MS, PACKAGE_ID,
};
use exact_module_door::lease::{Admission, HostCoordinatorRegistry, LeaseId, WaiterId};
use exact_module_door::{CallOrigin, DoorError, ModuleDoor};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as Json};
use std::collections::{BTreeMap, VecDeque};

/// Outcome of calling an operation through `ModuleDoor` without discarding queued admissions.
#[derive(Clone, Debug, PartialEq)]
pub enum DoorCallOutcome {
    /// The call ran. The second field holds the calls its release woke that other hosts
    /// queued on the same door; each goes to its own host's `drain_woken`.
    Settled(Json, Woken),
    Queued {
        request_id: u64,
        waiter: WaiterId,
    },
}

/// Calls the door granted a lease to, by request ID, in wake order.
pub type Woken = Vec<(u64, LeaseId)>;

/// Schema-declared Web refusal reason matching `LLP 1209.003` D1 table row 7.
pub const WEB_DECLARED_REFUSAL: &str =
    "Web does not provide OS-scheduled headless background sync wakes (LLP 1209.003 D1)";

/// Bounded headless wake execution budget (LLP 1209.003 D2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadlessWakeBudget {
    pub max_duration_ms: u64,
    pub max_items: usize,
}

impl Default for HeadlessWakeBudget {
    fn default() -> Self {
        Self {
            max_duration_ms: 25_000,
            max_items: 64,
        }
    }
}

/// Outcome recorded by the store owner when a headless background wake settles
/// (LLP 1192 D4, LLP 1209.003 D2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WakeOutcome {
    Drained {
        drained_count: usize,
    },
    /// OS expiration or teardown interrupted an in-flight send; store owner records `Unknown`.
    Unknown {
        reason: String,
        drained_before_stop: usize,
        interrupted_items: usize,
    },
    BudgetExhausted {
        drained_count: usize,
        remaining_items: usize,
    },
}

/// Account-scoped background sync registration so sign-out cancels only the retired account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountSchedule {
    pub account_id: String,
    pub registration: SyncRegistration,
}

/// A call admitted as `Queued`: `(account_id, operation, args)`, run when its lease is granted.
type QueuedCall = (String, String, BTreeMap<String, Json>);

/// Session-scoped native background host (zero process-wide mutable state, P12).
pub struct NativeBackgroundHost {
    session_id: u64,
    generation: u64,
    destroyed: bool,
    budget: HeadlessWakeBudget,
    schedules: BTreeMap<String, AccountSchedule>,
    wake_history: Vec<(String, WakeOutcome)>,
    queued: BTreeMap<u64, QueuedCall>,
    resumed: Vec<(u64, Result<Json, DoorError>)>,
}

impl NativeBackgroundHost {
    pub fn new(session_id: u64, generation: u64, budget: HeadlessWakeBudget) -> Self {
        Self {
            session_id,
            generation,
            destroyed: false,
            budget,
            schedules: BTreeMap::new(),
            wake_history: Vec::new(),
            queued: BTreeMap::new(),
            resumed: Vec::new(),
        }
    }

    pub fn session_id(&self) -> u64 {
        self.session_id
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_destroyed(&self) -> bool {
        self.destroyed
    }

    pub fn scoped_task_id(&self, task_id: &str) -> String {
        format!("exact.{}.{}.{task_id}", self.session_id, self.generation)
    }

    pub fn register_sync(
        &mut self,
        account_id: &str,
        registration: SyncRegistration,
    ) -> Result<(), BackgroundError> {
        if self.destroyed {
            return Err(BackgroundError::Destroyed);
        }
        if account_id.trim().is_empty() {
            return Err(BackgroundError::InvalidConstraint(
                "account_id must be non-empty; bind each schedule to an account".into(),
            ));
        }
        validate_sync_registration(&registration)?;
        self.schedules.insert(
            registration.task_id.clone(),
            AccountSchedule {
                account_id: account_id.into(),
                registration,
            },
        );
        Ok(())
    }

    pub fn unregister_sync(&mut self, task_id: &str) -> Result<bool, BackgroundError> {
        if self.destroyed {
            return Err(BackgroundError::Destroyed);
        }
        Ok(self.schedules.remove(task_id).is_some())
    }

    /// Sign-out fencing (LLP 1209.003 D2): cancels active wake schedules belonging strictly
    /// to `account_id`, retaining pending outbox partitions on disk and other accounts' tasks.
    pub fn cancel_account_schedules(&mut self, account_id: &str) -> Result<usize, BackgroundError> {
        if self.destroyed {
            return Err(BackgroundError::Destroyed);
        }
        let before = self.schedules.len();
        self.schedules
            .retain(|_, sched| sched.account_id != account_id);
        Ok(before - self.schedules.len())
    }

    pub fn active_task_ids(&self) -> Vec<String> {
        self.schedules.keys().cloned().collect()
    }

    pub fn wake_history(&self) -> &[(String, WakeOutcome)] {
        &self.wake_history
    }

    /// Runs a bounded headless outbox drain wake re-entering the LLP 1192 D4 store owner.
    /// Stops immediately on OS expiration (recording `WakeOutcome::Unknown`) or when
    /// `HeadlessWakeBudget` is reached.
    pub fn run_headless_wake(
        &mut self,
        task_id: &str,
        pending_outbox_items: usize,
        ms_per_item: u64,
        os_expired_after_items: Option<usize>,
    ) -> Result<WakeOutcome, BackgroundError> {
        if self.destroyed {
            return Err(BackgroundError::Destroyed);
        }
        if !self.schedules.contains_key(task_id) {
            return Err(BackgroundError::UnknownTask(task_id.into()));
        }
        let mut drained = 0usize;
        let mut elapsed_ms = 0u64;

        let outcome = loop {
            if drained >= pending_outbox_items {
                break WakeOutcome::Drained {
                    drained_count: drained,
                };
            }
            if os_expired_after_items.is_some_and(|stop_at| drained >= stop_at) {
                break WakeOutcome::Unknown {
                    reason: "os-expiration".into(),
                    drained_before_stop: drained,
                    interrupted_items: pending_outbox_items - drained,
                };
            }
            let next_elapsed = elapsed_ms.saturating_add(ms_per_item);
            if drained >= self.budget.max_items || next_elapsed > self.budget.max_duration_ms {
                break WakeOutcome::BudgetExhausted {
                    drained_count: drained,
                    remaining_items: pending_outbox_items - drained,
                };
            }
            elapsed_ms = next_elapsed;
            drained += 1;
        };

        self.wake_history.push((task_id.into(), outcome.clone()));
        Ok(outcome)
    }

    /// Executes an operation through `ModuleDoor` under `Binding::Real`, matching
    /// `BackgroundReducer`'s door trace alphabet (LLP 1172.008 E12).
    /// Only runs edge work on `Admission::Acquired(_) | Admission::Inherited(_)`;
    /// preserves `Admission::Queued(_)` without running or discarding the queued call.
    #[allow(clippy::too_many_arguments)]
    pub fn call_through_door(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        account_id: &str,
        operation: &str,
        args: BTreeMap<String, Json>,
        owner: u64,
        origin: CallOrigin,
    ) -> Result<DoorCallOutcome, DoorError> {
        if self.destroyed {
            return Err(DoorError::SessionDestroyed {
                session_id: self.session_id,
            });
        }
        let (ctx, admission) = door.admit_call(
            coords, PACKAGE_ID, operation, &args, owner, origin, false, true, false, None, None,
        )?;
        match admission {
            Admission::Acquired(_) | Admission::Inherited(_) => {}
            Admission::Queued(waiter) => {
                self.queued
                    .insert(ctx.request_id, (account_id.into(), operation.into(), args));
                return Ok(DoorCallOutcome::Queued {
                    request_id: ctx.request_id,
                    waiter,
                });
            }
        }
        let outcome = self.run_operation(account_id, operation, &args);
        let woken = door.deliver_reply(coords, ctx.request_id, &settled_reply(&outcome))?;
        let elsewhere = self.drain_woken(door, coords, woken);
        outcome.map(|value| DoorCallOutcome::Settled(value, elsewhere))
    }

    fn run_operation(
        &mut self,
        account_id: &str,
        operation: &str,
        args: &BTreeMap<String, Json>,
    ) -> Result<Json, DoorError> {
        let invalid = |err: BackgroundError| DoorError::Custom {
            code: "INVALID_CONSTRAINT".into(),
            message: format!("{err:?}"),
        };
        match operation {
            "registerSync" => {
                let flag = |key: &str| args.get(key).and_then(Json::as_bool).unwrap_or(false);
                let registration = SyncRegistration {
                    task_id: args
                        .get("taskId")
                        .and_then(Json::as_str)
                        .unwrap_or("")
                        .to_string(),
                    min_interval_ms: args
                        .get("minIntervalMs")
                        .and_then(Json::as_u64)
                        .unwrap_or(MIN_SYNC_INTERVAL_MS as u64),
                    constraints: TaskConstraints {
                        unmetered: flag("unmetered"),
                        charging: flag("charging"),
                        discretionary: false,
                    },
                };
                self.register_sync(account_id, registration)
                    .map(|()| json!(true))
                    .map_err(invalid)
            }
            "unregisterSync" => {
                let task_id = args.get("taskId").and_then(Json::as_str).unwrap_or("");
                self.unregister_sync(task_id)
                    .map(|existed| json!(existed))
                    .map_err(invalid)
            }
            other => Err(DoorError::Custom {
                code: "UnknownOperation".into(),
                message: format!("unsupported background operation `{other}`"),
            }),
        }
    }

    /// Runs each woken waiter this host queued, once, and settles it through the door so its
    /// lease is released; a destroyed host settles it with an error instead of running it.
    /// A caller that settles a call outside this host passes the woken list it got from
    /// `ModuleDoor::deliver_reply` here. Returns the granted calls this host did not queue,
    /// for their own hosts to run; entries already settled or cancelled are dropped.
    pub fn drain_woken(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        woken: Woken,
    ) -> Woken {
        let mut elsewhere = Vec::new();
        let mut pending: VecDeque<(u64, LeaseId)> = woken.into();
        while let Some((request_id, lease)) = pending.pop_front() {
            let Some((account_id, operation, args)) = self.queued.remove(&request_id) else {
                if door.holds_grant(request_id, lease) {
                    elsewhere.push((request_id, lease));
                }
                continue;
            };
            let outcome = if self.destroyed {
                Err(DoorError::SessionDestroyed {
                    session_id: self.session_id,
                })
            } else {
                self.run_operation(&account_id, &operation, &args)
            };
            match door.deliver_reply(coords, request_id, &settled_reply(&outcome)) {
                Ok(more) => {
                    pending.extend(more);
                    self.resumed.push((request_id, outcome));
                }
                Err(err) => self.resumed.push((request_id, Err(err))),
            }
        }
        elsewhere
    }

    /// Outcomes of queued calls that ran after their lease was granted, oldest first.
    pub fn take_resumed(&mut self) -> Vec<(u64, Result<Json, DoorError>)> {
        std::mem::take(&mut self.resumed)
    }

    /// Withdraws a queued call: it never runs and holds no lease or queue slot. If the door
    /// had already granted it a lease, the release runs the queued calls it wakes here and
    /// returns those other hosts queued. `None` when this host did not queue it.
    pub fn cancel_queued(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        request_id: u64,
    ) -> Option<Woken> {
        self.queued.remove(&request_id)?;
        let woken = door.cancel_call(coords, request_id);
        Some(self.drain_woken(door, coords, woken))
    }

    /// Cancels every queued call in the door, releasing any lease already granted to one,
    /// then tears the host down. Returns the calls those releases granted that other hosts
    /// queued, for their hosts to run.
    pub fn destroy_through_door(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
    ) -> Woken {
        let mut woken = Vec::new();
        for request_id in std::mem::take(&mut self.queued).into_keys() {
            woken.extend(door.cancel_call(coords, request_id));
        }
        self.destroy();
        woken.retain(|&(id, lease)| door.holds_grant(id, lease));
        woken
    }

    /// Deterministic teardown cancelling this session's scheduled wakes (P12, E9).
    pub fn destroy(&mut self) {
        self.destroyed = true;
        self.schedules.clear();
        self.wake_history.clear();
    }
}

fn settled_reply(outcome: &Result<Json, DoorError>) -> Result<Json, String> {
    match outcome {
        Ok(v) => Ok(v.clone()),
        Err(e) => Err(format!("{e:?}")),
    }
}
