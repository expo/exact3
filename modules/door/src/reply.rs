//! Resolve admitted calls and return the waiters their completion wakes.
use super::{validate_json_value, DoorError, DoorTraceEvent, ModuleDoor, PROTOCOL_VIOLATION};
use crate::lease::{HostCoordinatorRegistry, LeaseId};
use exact_module_schema::{evaluate_response_predicate, ResponsePredicate};
use serde_json::Value as Json;

impl ModuleDoor {
    /// Registers optional relational `response_predicates` for `(package_id, operation)` (`LLP 1196` D4).
    pub fn register_response_predicates(
        &mut self,
        package_id: impl Into<String>,
        predicates: Vec<ResponsePredicate>,
    ) {
        let pkg = package_id.into();
        for pred in predicates {
            self.response_predicates
                .entry((pkg.clone(), pred.operation.clone()))
                .or_default()
                .push(pred);
        }
    }

    /// Delivers a reply through the door, enforcing all `admission` relational `response_predicates`
    /// fail-closed with `protocol.violation` before committing completion (`LLP 1196` D4).
    pub fn deliver_reply(
        &mut self,
        coordinators: &mut HostCoordinatorRegistry,
        request_id: u64,
        reply: &Result<Json, String>,
    ) -> Result<Vec<(u64, LeaseId)>, DoorError> {
        let (result, woken) = self.deliver_reply_waking(coordinators, request_id, reply);
        result.map(|()| woken)
    }

    /// `deliver_reply`, returning the calls woken by the released lease whether the reply
    /// was accepted or refused by a response predicate, so a host runs them either way.
    pub fn deliver_reply_waking(
        &mut self,
        coordinators: &mut HostCoordinatorRegistry,
        request_id: u64,
        reply: &Result<Json, String>,
    ) -> (Result<(), DoorError>, Vec<(u64, LeaseId)>) {
        self.resolve_call(coordinators, request_id, reply.is_ok(), reply.as_ref().ok())
    }

    /// Completes a pending call once, releasing its lease and waking queued contenders (E2, E9, E12).
    pub fn complete_call(
        &mut self,
        coordinators: &mut HostCoordinatorRegistry,
        request_id: u64,
        mutated: bool,
    ) -> Result<Vec<(u64, LeaseId)>, DoorError> {
        let (result, woken) = self.resolve_call(coordinators, request_id, mutated, None);
        result.map(|()| woken)
    }

    fn resolve_call(
        &mut self,
        coordinators: &mut HostCoordinatorRegistry,
        request_id: u64,
        mutated: bool,
        value: Option<&Json>,
    ) -> (Result<(), DoorError>, Vec<(u64, LeaseId)>) {
        if self.resolved_calls.contains(&request_id) {
            return (
                Err(DoorError::DuplicateResolution { request_id }),
                Vec::new(),
            );
        }
        if self.leases.is_cancelled(request_id) {
            self.pending_calls.remove(&request_id);
            return (Err(DoorError::Cancelled { request_id }), Vec::new());
        }
        let Some(call) = self.pending_calls.get(&request_id) else {
            return (
                Err(DoorError::DuplicateResolution { request_id }),
                Vec::new(),
            );
        };
        let Some(lease) = call.lease else {
            return (Err(DoorError::LeasePending { request_id }), Vec::new());
        };
        let mut result = Ok(());
        if let Some(value) = value {
            let schema = &self.schemas[&call.package_id];
            let op = schema
                .operations
                .iter()
                .find(|op| op.name == call.operation)
                .expect("admitted operation");
            if let Err(error) = validate_json_value(schema, "result", &op.result, value) {
                return (Err(error), Vec::new());
            }
            let key = (call.package_id.clone(), call.operation.clone());
            if let Some(pred) = self.response_predicates.get(&key).and_then(|preds| {
                preds.iter().find(|pred| {
                    pred.admission && !evaluate_response_predicate(pred, &call.args, value)
                })
            }) {
                let reason = format!(
                    "{PROTOCOL_VIOLATION}: response predicate `{}` failed for `{}.{}`",
                    pred.name, call.package_id, call.operation
                );
                result = Err(DoorError::ProtocolViolation {
                    code: PROTOCOL_VIOLATION.into(),
                    package_id: call.package_id.clone(),
                    operation: call.operation.clone(),
                    predicate: pred.name.clone(),
                    reason,
                });
            }
        }
        let call = self
            .pending_calls
            .remove(&request_id)
            .expect("pending call");
        self.resolved_calls.insert(request_id);
        let woken = self.release_lease(coordinators, lease, mutated && result.is_ok());
        self.trace.push(match &result {
            Err(DoorError::ProtocolViolation { reason, .. }) => DoorTraceEvent::CallRefused {
                request_id,
                package_id: call.package_id,
                operation: call.operation,
                error: reason.clone(),
            },
            _ => DoorTraceEvent::CallCompleted {
                request_id,
                package_id: call.package_id,
                operation: call.operation,
            },
        });
        (result, woken)
    }
}
