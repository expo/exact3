//! `@exact/background`: Unified scheduled sync work and background transfers built
//! on exact3's shared Rust `Durable` capability engine (LLP 1172.008.000 §3.7,
//! LLP 1172.005 E11, LLP 1172.016 E8).
//!
//! Enforces platform-neutral scheduling constraints, `unregisterSync`, crash-safe
//! idempotent `Durable` transfers, and per-hop redirect `net.fetch` grant validation.
#![forbid(unsafe_code)]

pub mod native;
#[cfg(all(test, target_os = "macos"))]
mod swift_tests;
#[cfg(test)]
mod tests;

use exact_grants::Origin;
use exact_module_door::SessionGrants;
use exact_module_doubles::{L1Reducer, ReducerEffect, ReducerInput, ReducerState, StepEnv};
use exact_module_schema::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as Json};
use std::collections::BTreeMap;

pub const PACKAGE_ID: &str = "@exact/background";
pub const MIN_SYNC_INTERVAL_MS: i64 = 15_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskConstraints {
    pub unmetered: bool,
    pub charging: bool,
    pub discretionary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncRegistration {
    pub task_id: String,
    pub min_interval_ms: u64,
    pub constraints: TaskConstraints,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackgroundError {
    Destroyed,
    RedirectGrantDenied { hop: usize, url: String },
    InvalidRedirectUrl { hop: usize, url: String },
    InvalidConstraint(String),
    UnknownTask(String),
}

/// Validates EVERY redirect hop URL against the session's `net.fetch` origin grants
/// (closing exact2's Apple background transfer redirect grant bypass, LLP 1172.008.000 §3.7).
pub fn validate_redirect_chain(
    grants: &SessionGrants,
    urls: &[&str],
) -> Result<(), BackgroundError> {
    let allowed = grants.url_origins.get("net.fetch");
    for (hop, raw) in urls.iter().enumerate() {
        let origin = parse_http_origin(raw).ok_or_else(|| BackgroundError::InvalidRedirectUrl {
            hop,
            url: (*raw).to_string(),
        })?;
        let permitted = allowed.is_some_and(|origins| origins.contains(&origin));
        if !permitted {
            return Err(BackgroundError::RedirectGrantDenied {
                hop,
                url: (*raw).to_string(),
            });
        }
    }
    Ok(())
}

fn parse_http_origin(url: &str) -> Option<Origin> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme_lc = scheme.to_ascii_lowercase();
    if scheme_lc != "https" && scheme_lc != "http" {
        return None;
    }
    let default_port = if scheme_lc == "https" { 443 } else { 80 };
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty()
        || authority.contains('@')
        || authority
            .bytes()
            .any(|b| b < 0x20 || b == 0x7f || b == b'\\' || b.is_ascii_whitespace())
    {
        return None;
    }
    let (host, port) = if let Some(after_bracket) = authority.strip_prefix('[') {
        let (ipv6, tail) = after_bracket.split_once(']')?;
        if ipv6.is_empty() {
            return None;
        }
        let port = if tail.is_empty() {
            default_port
        } else {
            let digits = tail.strip_prefix(':')?;
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            digits.parse::<u16>().ok()?
        };
        (format!("[{ipv6}]"), port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        if h.is_empty() || h.contains(':') || p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        (h.to_string(), p.parse::<u16>().ok()?)
    } else {
        (authority.to_string(), default_port)
    };
    Some(Origin::new(&scheme_lc, &host, port))
}

pub fn schema() -> ModuleSchema {
    ModuleSchema {
        package_id: PACKAGE_ID.into(),
        kind: ModuleKind::FirstParty,
        version: "0.1.0".into(),
        doc: "Scheduled background sync and durable background transfers.".into(),
        allowed_profiles: vec![],
        coordinators: vec![],
        shapes: vec![ShapeDecl {
            name: "TransferReceipt".into(),
            fields: vec![
                FieldDecl {
                    name: "transferId".into(),
                    ty: TypeRef::String {
                        max_bytes: Some(128),
                    },
                    optional: false,
                    doc: "Stable durable transfer id.".into(),
                },
                FieldDecl {
                    name: "bytesTransferred".into(),
                    ty: TypeRef::Int {
                        min: Some(0),
                        max: None,
                    },
                    optional: false,
                    doc: "Total bytes transferred.".into(),
                },
            ],
            doc: "Durable background transfer outcome.".into(),
        }],
        enums: vec![],
        slices: vec![
            SliceDecl {
                name: "sync".into(),
                link_unit: "exact_background_sync".into(),
                shared_rust_core: Some("exact_pkg_background".into()),
                host_services: vec!["durable-store".into()],
                grants: vec![GrantSpec::Capability {
                    name: "background.sync".into(),
                }],
                contributions: vec![
                    BundleContribution::AndroidPermission {
                        name: "android.permission.ACCESS_NETWORK_STATE".into(),
                    },
                    BundleContribution::AndroidPermission {
                        name: "android.permission.RECEIVE_BOOT_COMPLETED".into(),
                    },
                    // One entry per array element: each task id is its own BGTaskScheduler
                    // identifier, listed by the app through the named build setting.
                    BundleContribution::InfoPlist {
                        key: "BGTaskSchedulerPermittedIdentifiers".into(),
                        value: "$(EXACT_BACKGROUND_TASK_IDENTIFIERS)".into(),
                    },
                    BundleContribution::InfoPlist {
                        key: "UIBackgroundModes".into(),
                        value: "fetch".into(),
                    },
                    BundleContribution::InfoPlist {
                        key: "UIBackgroundModes".into(),
                        value: "processing".into(),
                    },
                ],
                required_config_keys: vec![],
                doc: "Scheduled background sync registration.".into(),
            },
            SliceDecl {
                name: "transfer".into(),
                link_unit: "exact_background_transfer".into(),
                shared_rust_core: Some("exact_pkg_background".into()),
                host_services: vec!["durable-store".into()],
                grants: vec![GrantSpec::Capability {
                    name: "background.transfer".into(),
                }],
                contributions: vec![],
                required_config_keys: vec![],
                doc: "Crash-safe background upload/download transfers.".into(),
            },
        ],
        providers: vec![ProviderDecl {
            name: "default".into(),
            default_for_targets: Target::ALL.to_vec(),
            targets: Target::ALL
                .into_iter()
                .map(|t| TargetSupport {
                    target: t,
                    supported: !matches!(t, Target::Tvos | Target::Web),
                    min_os: None,
                    refusal_reason: match t {
                        Target::Tvos => Some(
                            "tvOS does not support persistent background sync/transfers".into(),
                        ),
                        Target::Web => Some(
                            "Web does not provide OS-scheduled headless background sync wakes (LLP 1209.003 D1)".into(),
                        ),
                        Target::Android => Some(
                            "Android serves scheduled sync only; background transfers have no Android adapter.".into(),
                        ),
                        _ => None,
                    },
                    binding: (!matches!(t, Target::Tvos | Target::Web))
                        .then(|| format!("background_{}", t.as_str())),
                    predicates: android_only(t, "sync"),
                    receipt_class: ReceiptClass::Unattended,
                })
                .collect(),
            contributions: vec![],
            required_config_keys: vec![],
        }],
        operations: vec![
            OperationDecl {
                name: "registerSync".into(),
                slice: "sync".into(),
                affinity: ExecutionAffinity::Pool,
                sync_from_owner: false,
                args: vec![
                    FieldDecl {
                        name: "taskId".into(),
                        ty: TypeRef::String {
                            max_bytes: Some(128),
                        },
                        optional: false,
                        doc: "Unique sync task id.".into(),
                    },
                    FieldDecl {
                        name: "minIntervalMs".into(),
                        ty: TypeRef::Int {
                            min: Some(MIN_SYNC_INTERVAL_MS),
                            max: None,
                        },
                        optional: false,
                        doc: "Minimum interval in milliseconds.".into(),
                    },
                    FieldDecl {
                        name: "unmetered".into(),
                        ty: TypeRef::Bool,
                        optional: true,
                        doc: "Require unmetered network.".into(),
                    },
                    FieldDecl {
                        name: "charging".into(),
                        ty: TypeRef::Bool,
                        optional: true,
                        doc: "Require external power.".into(),
                    },
                ],
                result: TypeRef::Bool,
                errors: vec!["INVALID_CONSTRAINT".into()],
                resources: vec![ResourceKey::new(PACKAGE_ID, "scheduler")],
                coordinators: vec![],
                contention: ContentionPolicy::Queue,
                retain_lease_across_callbacks: false,
                callbacks: vec![],
                durable: None,
                grants: vec![],
                requires_user_activation: false,
                requires_foreground: false,
                doc: "Register or update a periodic background sync task.".into(),
            },
            OperationDecl {
                name: "unregisterSync".into(),
                slice: "sync".into(),
                affinity: ExecutionAffinity::Pool,
                sync_from_owner: false,
                args: vec![FieldDecl {
                    name: "taskId".into(),
                    ty: TypeRef::String {
                        max_bytes: Some(128),
                    },
                    optional: false,
                    doc: "Sync task id to cancel.".into(),
                }],
                result: TypeRef::Bool,
                errors: vec![],
                resources: vec![ResourceKey::new(PACKAGE_ID, "scheduler")],
                coordinators: vec![],
                contention: ContentionPolicy::Queue,
                retain_lease_across_callbacks: false,
                callbacks: vec![],
                durable: None,
                grants: vec![],
                requires_user_activation: false,
                requires_foreground: false,
                doc: "Remove a scheduled background sync task.".into(),
            },
            OperationDecl {
                name: "enqueueTransfer".into(),
                slice: "transfer".into(),
                affinity: ExecutionAffinity::Pool,
                sync_from_owner: false,
                args: vec![
                    FieldDecl {
                        name: "transferId".into(),
                        ty: TypeRef::String {
                            max_bytes: Some(128),
                        },
                        optional: false,
                        doc: "Idempotent transfer key.".into(),
                    },
                    FieldDecl {
                        name: "url".into(),
                        ty: TypeRef::String {
                            max_bytes: Some(2048),
                        },
                        optional: false,
                        doc: "Target HTTP(S) URL checked against net.fetch grants.".into(),
                    },
                ],
                result: TypeRef::Named {
                    name: "TransferReceipt".into(),
                },
                errors: vec!["REDIRECT_DENIED".into(), "TRANSFER_FAILED".into()],
                resources: vec![ResourceKey::new(PACKAGE_ID, "transfers")],
                coordinators: vec![],
                contention: ContentionPolicy::Queue,
                retain_lease_across_callbacks: false,
                callbacks: vec![],
                durable: Some(RecoveryKind::Idempotent),
                grants: vec![GrantSpec::UrlOrigin {
                    capability: "net.fetch".into(),
                    arg: "url".into(),
                }],
                requires_user_activation: false,
                requires_foreground: false,
                doc: "Enqueue a crash-safe durable background transfer.".into(),
            },
        ],
        published_values: vec![],
        streams: vec![StreamDecl {
            name: "transferProgress".into(),
            slice: "transfer".into(),
            item: TypeRef::Float {
                min: Some(0.0),
                max: Some(1.0),
            },
            contract: StreamContract::LatestValue { window_ms: 16 },
            grants: vec![],
            doc: "Coalesced background transfer progress fraction.".into(),
        }],
        views: vec![],
        activation_roots: vec![ActivationRoot {
            id: "background-wake".into(),
            slice: "sync".into(),
            kind: ActivationKind::BackgroundWake,
            prewarm_safe: true,
            delegate_hook: Some("BGTaskScheduler".into()),
        }],
    }
}

/// Pure package-owned L1 reducer for `@exact/background` (`Binding::Double`, E12).
/// Persists registered tasks and completed transfers in `durable` state across crash/relaunch!
pub struct BackgroundReducer;

impl L1Reducer for BackgroundReducer {
    fn initial_state(&self) -> ReducerState {
        ReducerState {
            session: json!({"inFlightTransfers": {}}),
            durable: json!({"syncTasks": {}, "completedTransfers": {}}),
        }
    }

    fn step(
        &self,
        state: &ReducerState,
        input: &ReducerInput,
        _env: &StepEnv,
    ) -> (ReducerState, Vec<ReducerEffect>) {
        let mut next = state.clone();
        let mut effects = Vec::new();
        match input {
            ReducerInput::Call {
                request_id,
                operation,
                args,
            } => match operation.as_str() {
                "registerSync" => {
                    let task_id = args
                        .get("taskId")
                        .and_then(Json::as_str)
                        .unwrap_or("")
                        .to_string();
                    let min_interval = args
                        .get("minIntervalMs")
                        .and_then(Json::as_i64)
                        .unwrap_or(MIN_SYNC_INTERVAL_MS);
                    next.durable["syncTasks"][&task_id] = json!({
                        "minIntervalMs": min_interval,
                        "unmetered": args.get("unmetered").and_then(Json::as_bool).unwrap_or(false),
                        "charging": args.get("charging").and_then(Json::as_bool).unwrap_or(false),
                    });
                    effects.push(ReducerEffect::Reply {
                        request_id: *request_id,
                        result: Ok(json!(true)),
                    });
                }
                "unregisterSync" => {
                    let task_id = args.get("taskId").and_then(Json::as_str).unwrap_or("");
                    let existed = next.durable["syncTasks"]
                        .as_object_mut()
                        .and_then(|m| m.remove(task_id))
                        .is_some();
                    effects.push(ReducerEffect::Reply {
                        request_id: *request_id,
                        result: Ok(json!(existed)),
                    });
                }
                "enqueueTransfer" => {
                    let transfer_id = args
                        .get("transferId")
                        .and_then(Json::as_str)
                        .unwrap_or("")
                        .to_string();
                    let url = args
                        .get("url")
                        .and_then(Json::as_str)
                        .unwrap_or("")
                        .to_string();
                    next.session["inFlightTransfers"][transfer_id.clone()] = json!(request_id);
                    effects.push(ReducerEffect::DurableIntent {
                        durable_op_id: *request_id,
                        idempotency_key: format!("transfer:{transfer_id}"),
                        recovery: RecoveryKind::Idempotent,
                        payload: json!({"transferId": transfer_id, "url": url}),
                    });
                }
                _ => {}
            },
            ReducerInput::DurableResult {
                durable_op_id,
                idempotency_key,
                ok,
                payload,
            } => {
                let transfer_id = idempotency_key
                    .strip_prefix("transfer:")
                    .unwrap_or(idempotency_key)
                    .to_string();
                if let Some(map) = next.session["inFlightTransfers"].as_object_mut() {
                    map.remove(&transfer_id);
                }
                if *ok {
                    let bytes = payload["bytesTransferred"].as_u64().unwrap_or(0);
                    let receipt = json!({"transferId": transfer_id, "bytesTransferred": bytes});
                    next.durable["completedTransfers"][idempotency_key] = receipt.clone();
                    effects.push(ReducerEffect::Reply {
                        request_id: *durable_op_id,
                        result: Ok(receipt),
                    });
                } else {
                    effects.push(ReducerEffect::Reply {
                        request_id: *durable_op_id,
                        result: Err("TRANSFER_FAILED".into()),
                    });
                }
            }
            _ => {}
        }
        (next, effects)
    }
}

/// Validates that a batch of registered constraints honors minimum bounds.
pub fn validate_sync_registration(reg: &SyncRegistration) -> Result<(), BackgroundError> {
    if reg.task_id.trim().is_empty() {
        return Err(BackgroundError::InvalidConstraint(
            "task_id must be non-empty".into(),
        ));
    }
    if reg.min_interval_ms < MIN_SYNC_INTERVAL_MS as u64 || reg.min_interval_ms > i64::MAX as u64 {
        return Err(BackgroundError::InvalidConstraint(format!(
            "min_interval_ms ({}) outside valid range {MIN_SYNC_INTERVAL_MS}..={}",
            reg.min_interval_ms,
            i64::MAX
        )));
    }
    Ok(())
}

/// Helper summarizing active sync registrations from durable state.
pub fn registered_sync_ids(durable: &Json) -> BTreeMap<String, u64> {
    durable["syncTasks"]
        .as_object()
        .map(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), v["minIntervalMs"].as_u64().unwrap_or(0)))
                .collect()
        })
        .unwrap_or_default()
}

/// On Android, a predicate serving only `slice`; elsewhere none.
fn android_only(target: Target, slice: &str) -> Vec<SupportPredicate> {
    if target != Target::Android {
        return vec![];
    }
    vec![SupportPredicate {
        field: SLICE_PREDICATE.into(),
        allowed_values: vec![slice.into()],
    }]
}
