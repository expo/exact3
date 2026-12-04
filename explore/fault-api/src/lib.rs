//! Shared schedule, fault, and simulation trace vocabulary (LLP 1201 D4).
//!
//! Narrow interface crate (LLP 1177.010 W3) shared across UI exploration,
//! stateful data actors, durability-honest store doubles, and deterministic
//! simulation harnesses. Linked only into verification and test binaries (P9).
#![forbid(unsafe_code)]

pub mod sim_backend;
pub mod tiers;
pub use sim_backend::{
    dispatch_wire_request, serve_jsonl_loop, ExternalSimProvenance, JsonLinesSimBackend,
    ProcessSimBackend, SimBackend, SimBackendError, SimBackendReply, SimBackendRequest,
    SimHttpRequest, SimHttpResponse, SnapshotId,
};
pub use tiers::{
    audit_js_module, audit_native_rust_crate, audit_pure_wasm_bytes,
    js_determinism_envelope_prelude, ArtifactTier, TierAuditReport, TierViolation,
};

use serde::{Deserialize, Serialize};
use std::fmt::{self, Display, Formatter};

/// Maximum reorder window permitted in a bounded fault plan.
pub const MAX_REORDER_WINDOW: u8 = 8;

/// Identifies a door, actor, or transport endpoint within a simulation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct EndpointId(pub u32);

/// Order-preserving canonical request/completion ticket.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CanonicalTicket(pub u64);

/// Identifies a stateful actor stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct StreamId(pub u32);

/// Monotonic account-partition epoch for isolation and fencing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AccountEpoch(pub u64);

/// Discrete virtual clock step (avoids unbounded `u64` alphabets in bounded exploration).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClockStepKind {
    /// Advance virtual clock to the next scheduled timer or continuation deadline.
    NextDeadline,
    /// Advance virtual clock by a strictly positive fixed millisecond delta.
    FixedDeltaMs(u32),
}

/// Outcome delivered to a door or actor ticket.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeliveryOutcome {
    Ok,
    Failed { code: String },
    TimedOut,
    Dropped,
}

/// Fault injected at the `store/api::Store` durability boundary (LLP 1201 D3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StoreFaultKind {
    /// Definite pre-commit refusal leaving the batch absent and handle usable.
    DefiniteRefusal,
    /// Indeterminate host failure poisoning the handle until reopen; batch is wholly
    /// present (`persisted = true`) or wholly absent (`persisted = false`).
    IndeterminateCommit { persisted: bool },
    /// Process crash rolling live state back to durable plus at most `keep_relaxed_prefix`
    /// un-flushed relaxed commits.
    Crash { keep_relaxed_prefix: u16 },
    /// Reopen the store after a crash or indeterminate failure.
    Reopen,
    /// Another writer opens at a higher epoch, superseding stale handles.
    TakeoverEpoch,
    /// Resident collection window reaches its declared bound (`Overflowed`).
    Overflowed,
}

/// Host and session lifecycle transitions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LifecycleEvent {
    SuspendBackground,
    ExpiringActivity,
    BfcacheSuspend,
    BfcacheResume,
    PlanReload,
    AccountSwitch(AccountEpoch),
}

/// Explicit sandbox or VM resource containment limit fault (LLP 1189 E4, E5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SandboxLimitKind {
    Heap,
    Fuel,
    WallBackstop,
}

/// Fault or administrative transition injected into a pluggable external backend simulator (LLP 1203 D5).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "fault")]
pub enum BackendFaultKind {
    ServerCrashRestart,
    RevokeSession { subject: String },
    RevokeScope { scope: String, subject: String },
    AdoptSchema { generation: u64 },
    DiskFsyncFail,
    Custom { name: String, payload_json: String },
}

/// One deterministic event in a joint UI + actor + store + backend simulation schedule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum SimEvent {
    UiInput {
        target: String,
        action: String,
    },
    ClockStep {
        step: ClockStepKind,
    },
    Deliver {
        target: EndpointId,
        ticket: CanonicalTicket,
        seq: Option<u64>,
        outcome: DeliveryOutcome,
    },
    Reorder {
        endpoint: EndpointId,
        window: u8,
    },
    Duplicate {
        target: EndpointId,
        ticket: CanonicalTicket,
        seq: Option<u64>,
    },
    Cancel {
        target: EndpointId,
        ticket: CanonicalTicket,
    },
    CreditGrant {
        stream: StreamId,
        delta_items: u32,
        max_bytes: u32,
    },
    StoreFault {
        fault: StoreFaultKind,
    },
    Lifecycle {
        event: LifecycleEvent,
    },
    SandboxLimit {
        limit: SandboxLimitKind,
    },
    BackendFault {
        action: BackendFaultKind,
    },
}

/// Refusal returned when a `FaultPlan` violates structural bounds (P13).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanError {
    ZeroStepBudget,
    ReorderWindowTooLarge { window: u8, limit: u8 },
    TooManyEvents { events: usize, max_steps: u32 },
    ZeroClockDelta { index: usize },
    InvalidEventReorderWindow { index: usize, window: u8, limit: u8 },
    EmptyCreditGrant { index: usize },
    InvalidBackendFault { index: usize, reason: &'static str },
}

impl Display for PlanError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroStepBudget => f.write_str("max_steps must be positive; set max_steps >= 1"),
            Self::ReorderWindowTooLarge { window, limit } => {
                write!(
                    f,
                    "max_reorder_window {window} exceeds {limit}; lower max_reorder_window to at most {limit}"
                )
            }
            Self::TooManyEvents { events, max_steps } => {
                write!(
                    f,
                    "plan has {events} events exceeding max_steps {max_steps}; trim events or raise max_steps"
                )
            }
            Self::ZeroClockDelta { index } => {
                write!(
                    f,
                    "event {index} has FixedDeltaMs(0); pass a positive delta or NextDeadline"
                )
            }
            Self::InvalidEventReorderWindow {
                index,
                window,
                limit,
            } => {
                write!(
                    f,
                    "event {index} reorder window {window} is outside 1..={limit}; choose a window in range"
                )
            }
            Self::EmptyCreditGrant { index } => {
                write!(
                    f,
                    "event {index} grants zero items and zero bytes; grant positive credit"
                )
            }
            Self::InvalidBackendFault { index, reason } => {
                write!(f, "event {index} has invalid backend fault: {reason}")
            }
        }
    }
}

impl std::error::Error for PlanError {}

/// Bounded simulation configuration and initial event sequence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FaultPlan {
    pub seed: u64,
    pub max_steps: u32,
    pub max_reorder_window: u8,
    pub events: Vec<SimEvent>,
}

impl FaultPlan {
    pub fn validate(&self) -> Result<(), PlanError> {
        if self.max_steps == 0 {
            return Err(PlanError::ZeroStepBudget);
        }
        if self.max_reorder_window > MAX_REORDER_WINDOW {
            return Err(PlanError::ReorderWindowTooLarge {
                window: self.max_reorder_window,
                limit: MAX_REORDER_WINDOW,
            });
        }
        if self.events.len() > self.max_steps as usize {
            return Err(PlanError::TooManyEvents {
                events: self.events.len(),
                max_steps: self.max_steps,
            });
        }
        for (index, event) in self.events.iter().enumerate() {
            match event {
                SimEvent::ClockStep {
                    step: ClockStepKind::FixedDeltaMs(0),
                } => return Err(PlanError::ZeroClockDelta { index }),
                SimEvent::Reorder { window, .. }
                    if *window == 0 || *window > self.max_reorder_window =>
                {
                    return Err(PlanError::InvalidEventReorderWindow {
                        index,
                        window: *window,
                        limit: self.max_reorder_window,
                    });
                }
                SimEvent::CreditGrant {
                    delta_items: 0,
                    max_bytes: 0,
                    ..
                } => return Err(PlanError::EmptyCreditGrant { index }),
                SimEvent::BackendFault { action } => match action {
                    BackendFaultKind::RevokeSession { subject } if subject.trim().is_empty() => {
                        return Err(PlanError::InvalidBackendFault {
                            index,
                            reason: "revoke-session requires a nonempty subject",
                        });
                    }
                    BackendFaultKind::RevokeScope { scope, subject }
                        if scope.trim().is_empty() || subject.trim().is_empty() =>
                    {
                        return Err(PlanError::InvalidBackendFault {
                            index,
                            reason: "revoke-scope requires nonempty scope and subject",
                        });
                    }
                    BackendFaultKind::Custom { name, .. } if name.trim().is_empty() => {
                        return Err(PlanError::InvalidBackendFault {
                            index,
                            reason: "custom backend fault requires a nonempty name",
                        });
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        Ok(())
    }
}

/// Refusal returned when shrinking cannot establish a failing witness.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShrinkError {
    InitialTracePassed,
}

impl Display for ShrinkError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::InitialTracePassed => {
                f.write_str("cannot shrink a passing trace; supply a trace whose predicate fails")
            }
        }
    }
}

impl std::error::Error for ShrinkError {}

/// Replayable counterexample trace carrying its deterministic seed and events.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleTrace {
    pub seed: u64,
    pub events: Vec<SimEvent>,
}

impl ScheduleTrace {
    /// Deterministically shrinks this trace until no single event removal preserves `fails`.
    /// Returns `Err(ShrinkError::InitialTracePassed)` if `fails(&self.events)` is false.
    pub fn shrink<F>(&self, mut fails: F) -> Result<Self, ShrinkError>
    where
        F: FnMut(&[SimEvent]) -> bool,
    {
        if !fails(&self.events) {
            return Err(ShrinkError::InitialTracePassed);
        }
        let mut best = self.events.clone();
        let mut chunk = best.len() / 2;
        while chunk > 1 {
            let mut offset = 0;
            while offset < best.len() && best.len() > chunk {
                let end = (offset + chunk).min(best.len());
                let mut candidate = Vec::with_capacity(best.len() - (end - offset));
                candidate.extend_from_slice(&best[..offset]);
                candidate.extend_from_slice(&best[end..]);
                if fails(&candidate) {
                    best = candidate;
                } else {
                    offset += chunk;
                }
            }
            chunk /= 2;
        }
        loop {
            let mut removed = false;
            for index in 0..best.len() {
                let mut candidate = Vec::with_capacity(best.len() - 1);
                candidate.extend_from_slice(&best[..index]);
                candidate.extend_from_slice(&best[index + 1..]);
                if fails(&candidate) {
                    best = candidate;
                    removed = true;
                    break;
                }
            }
            if !removed {
                break;
            }
        }
        Ok(Self {
            seed: self.seed,
            events: best,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ui(target: &str, action: &str) -> SimEvent {
        SimEvent::UiInput {
            target: target.into(),
            action: action.into(),
        }
    }

    #[test]
    fn valid_fault_plan_accepts_all_event_families() {
        let plan = FaultPlan {
            seed: 42,
            max_steps: 16,
            max_reorder_window: 2,
            events: vec![
                ui("save-btn", "press"),
                SimEvent::ClockStep {
                    step: ClockStepKind::FixedDeltaMs(50),
                },
                SimEvent::Reorder {
                    endpoint: EndpointId(1),
                    window: 2,
                },
                SimEvent::Deliver {
                    target: EndpointId(1),
                    ticket: CanonicalTicket(7),
                    seq: Some(0),
                    outcome: DeliveryOutcome::Ok,
                },
                SimEvent::StoreFault {
                    fault: StoreFaultKind::Crash {
                        keep_relaxed_prefix: 0,
                    },
                },
                SimEvent::Lifecycle {
                    event: LifecycleEvent::AccountSwitch(AccountEpoch(2)),
                },
                SimEvent::SandboxLimit {
                    limit: SandboxLimitKind::Fuel,
                },
                SimEvent::BackendFault {
                    action: BackendFaultKind::RevokeScope {
                        scope: "room:1".into(),
                        subject: "user:a".into(),
                    },
                },
            ],
        };
        assert_eq!(plan.validate(), Ok(()));
    }

    #[test]
    fn seeded_invalid_fault_plan_is_refused() {
        let zero_budget = FaultPlan {
            seed: 1,
            max_steps: 0,
            max_reorder_window: 2,
            events: vec![],
        };
        assert_eq!(zero_budget.validate(), Err(PlanError::ZeroStepBudget));

        let wide_reorder = FaultPlan {
            seed: 1,
            max_steps: 4,
            max_reorder_window: MAX_REORDER_WINDOW + 1,
            events: vec![],
        };
        assert_eq!(
            wide_reorder.validate(),
            Err(PlanError::ReorderWindowTooLarge {
                window: MAX_REORDER_WINDOW + 1,
                limit: MAX_REORDER_WINDOW,
            })
        );

        let zero_clock = FaultPlan {
            seed: 1,
            max_steps: 4,
            max_reorder_window: 2,
            events: vec![SimEvent::ClockStep {
                step: ClockStepKind::FixedDeltaMs(0),
            }],
        };
        assert_eq!(
            zero_clock.validate(),
            Err(PlanError::ZeroClockDelta { index: 0 })
        );

        let bad_event_reorder = FaultPlan {
            seed: 1,
            max_steps: 4,
            max_reorder_window: 2,
            events: vec![SimEvent::Reorder {
                endpoint: EndpointId(0),
                window: 3,
            }],
        };
        assert_eq!(
            bad_event_reorder.validate(),
            Err(PlanError::InvalidEventReorderWindow {
                index: 0,
                window: 3,
                limit: 2,
            })
        );

        let zero_credit = FaultPlan {
            seed: 1,
            max_steps: 4,
            max_reorder_window: 2,
            events: vec![SimEvent::CreditGrant {
                stream: StreamId(0),
                delta_items: 0,
                max_bytes: 0,
            }],
        };
        assert_eq!(
            zero_credit.validate(),
            Err(PlanError::EmptyCreditGrant { index: 0 })
        );

        let too_many = FaultPlan {
            seed: 1,
            max_steps: 1,
            max_reorder_window: 2,
            events: vec![ui("a", "tap"), ui("b", "tap")],
        };
        assert_eq!(
            too_many.validate(),
            Err(PlanError::TooManyEvents {
                events: 2,
                max_steps: 1,
            })
        );

        let empty_revoke = FaultPlan {
            seed: 1,
            max_steps: 4,
            max_reorder_window: 2,
            events: vec![SimEvent::BackendFault {
                action: BackendFaultKind::RevokeScope {
                    scope: "".into(),
                    subject: "user:a".into(),
                },
            }],
        };
        assert!(matches!(
            empty_revoke.validate(),
            Err(PlanError::InvalidBackendFault { index: 0, .. })
        ));
    }

    #[test]
    fn seeded_shrink_refuses_passing_trace() {
        let trace = ScheduleTrace {
            seed: 9,
            events: vec![ui("a", "tap")],
        };
        assert_eq!(
            trace.shrink(|_| false),
            Err(ShrinkError::InitialTracePassed)
        );
    }

    #[test]
    fn seeded_shrink_reaches_single_deletion_minimal_witness() {
        let crash = SimEvent::StoreFault {
            fault: StoreFaultKind::Crash {
                keep_relaxed_prefix: 0,
            },
        };
        let reopen = SimEvent::StoreFault {
            fault: StoreFaultKind::Reopen,
        };
        let trace = ScheduleTrace {
            seed: 99,
            events: vec![
                ui("noise-1", "tap"),
                ui("edit", "type"),
                ui("noise-2", "tap"),
                crash.clone(),
                ui("noise-3", "tap"),
                reopen.clone(),
                ui("noise-4", "tap"),
            ],
        };
        // Defect requires edit -> crash -> reopen in order.
        let predicate = |events: &[SimEvent]| {
            let mut stage = 0;
            for event in events {
                if stage == 0 && *event == ui("edit", "type") {
                    stage = 1;
                } else if stage == 1 && *event == crash {
                    stage = 2;
                } else if stage == 2 && *event == reopen {
                    stage = 3;
                }
            }
            stage == 3
        };
        let first = trace.shrink(predicate).unwrap();
        let second = trace.shrink(predicate).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.seed, 99);
        assert_eq!(
            first.events,
            vec![ui("edit", "type"), crash.clone(), reopen.clone()]
        );
        // Single-deletion minimality: removing any one event clears the failure.
        for index in 0..first.events.len() {
            let mut shorter = first.events.clone();
            shorter.remove(index);
            assert!(!predicate(&shorter));
        }
    }
}
