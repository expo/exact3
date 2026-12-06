//! Session-scoped native host adapter for `@exact/local-auth`
//! (LLP 1209.003 D1 row 4, LLP 1172.008 E2/E3/E7/E12).
//!
//! Enforces `ModuleDoor` grants (`local-auth`), foreground + user-activation gating,
//! non-empty localized reason validation, lockout/cancellation error classification,
//! zero cached unlock state across sessions (P12), and deterministic `destroy()`.
#![forbid(unsafe_code)]

use crate::{
    AuthEvaluator, BiometricStrength, EvaluationEnvironment, LocalAuthCapabilities, LocalAuthError,
    PACKAGE_ID,
};
use exact_module_door::lease::{Admission, HostCoordinatorRegistry};
use exact_module_door::{CallContext, CallOrigin, DoorError, ModuleDoor};
use serde_json::{json, Value as Json};
use std::collections::BTreeMap;

/// Session-scoped native evaluator edge injected into `LocalAuthNativeHost`.
pub trait LocalAuthEdge: AuthEvaluator + Send {
    fn invalidate(&mut self);
    fn is_invalidated(&self) -> bool;
}

/// Honest refusal edge used when no platform biometric evaluator bridge is bound (LLP 1172.008 E12).
#[derive(Default)]
pub struct UnboundLocalAuthEdge {
    invalidated: bool,
}

impl AuthEvaluator for UnboundLocalAuthEdge {
    fn capabilities(&self) -> LocalAuthCapabilities {
        LocalAuthCapabilities::evaluate(
            BiometricStrength::None,
            false,
            EvaluationEnvironment::Device,
        )
    }

    fn evaluate_prompt(
        &self,
        _reason: &str,
        _require_strong_for_secret: bool,
        _ctx: &CallContext,
    ) -> Result<(), LocalAuthError> {
        if self.invalidated {
            return Err(LocalAuthError::UserCancelled);
        }
        Err(LocalAuthError::Unavailable(
            "no platform local-auth bridge bound".into(),
        ))
    }
}

impl LocalAuthEdge for UnboundLocalAuthEdge {
    fn invalidate(&mut self) {
        self.invalidated = true;
    }

    fn is_invalidated(&self) -> bool {
        self.invalidated
    }
}

/// Session-scoped native host for `@exact/local-auth` executing behind `ModuleDoor` (`Binding::Real`).
/// Never caches unlock approval across sessions; every `authenticate` call evaluates fresh.
pub struct LocalAuthNativeHost<E: LocalAuthEdge> {
    edge: E,
    authenticated_count: u64,
}

impl<E: LocalAuthEdge> LocalAuthNativeHost<E> {
    pub fn new(edge: E) -> Self {
        Self {
            edge,
            authenticated_count: 0,
        }
    }

    pub fn is_destroyed(&self) -> bool {
        self.edge.is_invalidated()
    }

    pub fn authenticated_count(&self) -> u64 {
        self.authenticated_count
    }

    /// Executes `canAuthenticate` through `ModuleDoor`.
    pub fn can_authenticate(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        owner: u64,
    ) -> Result<Json, DoorError> {
        let (ctx, admission) = door.admit_call(
            coords,
            PACKAGE_ID,
            "canAuthenticate",
            &BTreeMap::new(),
            owner,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None,
        )?;
        if !matches!(admission, Admission::Acquired(_) | Admission::Inherited(_)) {
            door.cancel_call(coords, ctx.request_id);
            return Err(DoorError::Busy {
                resource: "prompt".into(),
            });
        }
        let caps = self.edge.capabilities();
        let biometry = match caps.biometry {
            BiometricStrength::None => "none",
            BiometricStrength::WeakClass2 => "weak-class2",
            BiometricStrength::StrongClass3 => "strong-class3",
        };
        let value = json!({
            "biometry": biometry,
            "canProtectSecrets": caps.can_protect_secrets,
        });
        door.deliver_reply(coords, ctx.request_id, &Ok(value.clone()))?;
        Ok(value)
    }

    /// Executes `authenticate` through `ModuleDoor` (enforces `local-auth` grant, user activation,
    /// foreground, non-empty reason, and fresh prompt evaluation).
    pub fn authenticate(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        owner: u64,
        user_activation: bool,
        foreground: bool,
        reason: &str,
    ) -> Result<Json, DoorError> {
        let args = BTreeMap::from([("reason".into(), json!(reason))]);
        let (ctx, admission) = door.admit_call(
            coords,
            PACKAGE_ID,
            "authenticate",
            &args,
            owner,
            if user_activation {
                CallOrigin::UserGesture
            } else {
                CallOrigin::App
            },
            user_activation,
            foreground,
            false,
            None,
            None,
        )?;
        if !matches!(admission, Admission::Acquired(_) | Admission::Inherited(_)) {
            door.cancel_call(coords, ctx.request_id);
            return Err(DoorError::Busy {
                resource: "prompt".into(),
            });
        }
        if reason.trim().is_empty() {
            let code = "InvalidReason".to_string();
            door.deliver_reply(coords, ctx.request_id, &Err(code.clone()))?;
            return Err(DoorError::InvalidArgument {
                field: "reason".into(),
                reason: "localized authentication reason must not be empty".into(),
            });
        }
        match self.edge.evaluate_prompt(reason, false, &ctx) {
            Ok(()) => {
                self.authenticated_count += 1;
                let value = json!(true);
                door.deliver_reply(coords, ctx.request_id, &Ok(value.clone()))?;
                Ok(value)
            }
            Err(err) => {
                let code = match err {
                    LocalAuthError::UserCancelled => "UserCancelled",
                    LocalAuthError::BiometryLockedOut => "BiometryLockedOut",
                    LocalAuthError::WeakBiometryRefused => "WeakBiometryRefused",
                    LocalAuthError::ForegroundRequired => "ForegroundRequired",
                    LocalAuthError::UserActivationRequired => "UserActivationRequired",
                    LocalAuthError::SecretUnavailable(_) => "SecretUnavailable",
                    LocalAuthError::Unavailable(_) => "Unavailable",
                    LocalAuthError::NotFound => "NotFound",
                };
                door.deliver_reply(coords, ctx.request_id, &Err(code.into()))?;
                Err(DoorError::Custom {
                    code: code.into(),
                    message: format!("local-auth failed: {code}"),
                })
            }
        }
    }

    /// Invalidates the OS authentication context, clears counters, and destroys the door.
    pub fn destroy(&mut self, door: &mut ModuleDoor, coords: &mut HostCoordinatorRegistry) {
        self.authenticated_count = 0;
        self.edge.invalidate();
        door.destroy(coords);
    }

    /// Runs the canonical `@exact/local-auth` scenario for L0/L1/Real door-alphabet trace parity (E12).
    pub fn run_canonical_scenario(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
    ) -> Result<(Json, Json), DoorError> {
        let caps = self.can_authenticate(door, coords, 1)?;
        let ok = self.authenticate(door, coords, 1, true, true, "Unlock your notes")?;
        self.destroy(door, coords);
        Ok((caps, ok))
    }
}
