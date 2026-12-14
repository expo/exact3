//! Strict `grants.json` v1 JSON parser (`Ibex design record 0013` §3, `deny_unknown_fields`).

use crate::policy::{
    AppGrantPolicy, CarrierBudgetSpec, PackageGrantConfig, RunnerEntitlement,
    ALLOWED_INJECT_GLOBALS, APP_PRINCIPAL,
};
use crate::{
    namespace_refusal, origin_grant, presence_words, subdomains, valid_name, FetchTarget, Grant,
    GrantSet, HttpMethod, PathPrefix, Presence, PRESENCE_PREFIX,
};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

enum ParsedEntry {
    Runtime(Grant, Option<Presence>),
    Runner(RunnerEntitlement),
}

/// Parse `grants.json` v1 strictly, failing closed on any unknown field or invalid target.
pub(crate) fn parse_policy_json(input: &str) -> Result<AppGrantPolicy, String> {
    let root: Value =
        serde_json::from_str(input).map_err(|e| format!("invalid grants.json: {e}"))?;
    let obj = root
        .as_object()
        .ok_or_else(|| "grants.json root must be a JSON object".to_string())?;
    deny_unknown_keys(obj, &["version", "app", "packages", "limits"], "root")?;

    let version = obj
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| "grants.json requires integer `version: 1`".to_string())?;
    if version != 1 {
        return Err(format!(
            "unsupported grants.json version `{version}` (expected 1)"
        ));
    }

    let mut app = GrantSet::none();
    let mut app_secret_presence = BTreeMap::new();
    let mut runner_entitlements = BTreeSet::new();
    if let Some(app_val) = obj.get("app") {
        let entries = app_val
            .as_array()
            .ok_or_else(|| "`app` must be a JSON array of grants".to_string())?;
        for (idx, entry) in entries.iter().enumerate() {
            match parse_grant_entry(entry, true, &format!("app[{idx}]"))? {
                ParsedEntry::Runtime(grant, presence) => {
                    if let (Grant::SecretKeep(name), Some(pres)) = (&grant, presence) {
                        app_secret_presence.insert(name.clone(), pres);
                    }
                    app = app.with(grant);
                }
                ParsedEntry::Runner(ent) => {
                    runner_entitlements.insert(ent);
                }
            }
        }
    }

    let mut packages = BTreeMap::new();
    if let Some(pkgs_val) = obj.get("packages") {
        let pkgs_obj = pkgs_val
            .as_object()
            .ok_or_else(|| "`packages` must be a JSON object".to_string())?;
        for (pkg_id, cfg_val) in pkgs_obj {
            if pkg_id.is_empty() || pkg_id == APP_PRINCIPAL {
                return Err(format!(
                    "invalid package principal `{pkg_id}` in `packages`"
                ));
            }
            if pkg_id.chars().any(char::is_control) {
                return Err(format!(
                    "package principal `{pkg_id}` contains control chars"
                ));
            }
            let cfg = parse_package_config(pkg_id, cfg_val)?;
            packages.insert(pkg_id.clone(), cfg);
        }
    }

    let limits = match obj.get("limits") {
        Some(v) => parse_limits_map(v, "limits")?,
        None => BTreeMap::new(),
    };

    Ok(AppGrantPolicy {
        version: 1,
        app,
        app_secret_presence,
        runner_entitlements,
        packages,
        limits,
    })
}

fn deny_unknown_keys(obj: &Map<String, Value>, allowed: &[&str], ctx: &str) -> Result<(), String> {
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("{ctx}: unknown field `{key}`"));
        }
    }
    Ok(())
}

fn require_str<'a>(obj: &'a Map<String, Value>, key: &str, ctx: &str) -> Result<&'a str, String> {
    obj.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{ctx}: missing or non-string field `{key}`"))
}

fn parse_package_config(pkg_id: &str, val: &Value) -> Result<PackageGrantConfig, String> {
    let ctx = format!("packages[{pkg_id}]");
    let obj = val
        .as_object()
        .ok_or_else(|| format!("{ctx} must be a JSON object"))?;
    deny_unknown_keys(
        obj,
        &["injectGlobals", "allowImporters", "grants", "limits"],
        &ctx,
    )?;

    let mut inject_globals = BTreeSet::new();
    if let Some(ig_val) = obj.get("injectGlobals") {
        let arr = ig_val
            .as_array()
            .ok_or_else(|| format!("{ctx}.injectGlobals must be an array"))?;
        for item in arr {
            let name = item
                .as_str()
                .ok_or_else(|| format!("{ctx}.injectGlobals entries must be strings"))?;
            if !ALLOWED_INJECT_GLOBALS.contains(&name) {
                return Err(format!(
                    "{ctx}.injectGlobals refuses `{name}` (allowed: fetch, WebSocket)"
                ));
            }
            inject_globals.insert(name.to_string());
        }
    }

    let allow_importers = if let Some(ai_val) = obj.get("allowImporters") {
        let arr = ai_val
            .as_array()
            .ok_or_else(|| format!("{ctx}.allowImporters must be an array"))?;
        let mut set = BTreeSet::new();
        for item in arr {
            let imp = item
                .as_str()
                .ok_or_else(|| format!("{ctx}.allowImporters entries must be strings"))?;
            if imp.is_empty() || imp.chars().any(char::is_control) {
                return Err(format!(
                    "{ctx}.allowImporters contains invalid entry `{imp}`"
                ));
            }
            set.insert(imp.to_string());
        }
        set
    } else {
        [APP_PRINCIPAL.to_string()].into_iter().collect()
    };

    let mut grants = GrantSet::none();
    if let Some(grants_val) = obj.get("grants") {
        let arr = grants_val
            .as_array()
            .ok_or_else(|| format!("{ctx}.grants must be an array"))?;
        for (idx, entry) in arr.iter().enumerate() {
            match parse_grant_entry(entry, false, &format!("{ctx}.grants[{idx}]"))? {
                ParsedEntry::Runtime(grant, _) => grants = grants.with(grant),
                ParsedEntry::Runner(_) => {
                    return Err(format!(
                        "{ctx}.grants[{idx}]: runner entitlements are allowed on `app` only"
                    ));
                }
            }
        }
    }

    let limits = match obj.get("limits") {
        Some(v) => parse_limits_map(v, &format!("{ctx}.limits"))?,
        None => BTreeMap::new(),
    };

    Ok(PackageGrantConfig {
        inject_globals,
        allow_importers,
        grants,
        limits,
    })
}

fn parse_grant_entry(
    val: &Value,
    allow_runner_entitlements: bool,
    ctx: &str,
) -> Result<ParsedEntry, String> {
    let obj = val
        .as_object()
        .ok_or_else(|| format!("{ctx}: grant must be a JSON object"))?;
    let cap = require_str(obj, "cap", ctx)?;
    match cap {
        "net.fetch" => {
            deny_unknown_keys(obj, &["cap", "target", "methods"], ctx)?;
            let target_val = obj
                .get("target")
                .ok_or_else(|| format!("{ctx}: missing `target`"))?;
            let target = parse_fetch_target(target_val, &format!("{ctx}.target"))?;
            if let Some(m_val) = obj.get("methods") {
                let arr = m_val
                    .as_array()
                    .ok_or_else(|| format!("{ctx}.methods must be an array"))?;
                if arr.is_empty() {
                    return Err(format!("{ctx}.methods must not be empty"));
                }
                let mut methods = BTreeSet::new();
                for item in arr {
                    let tok = item
                        .as_str()
                        .ok_or_else(|| format!("{ctx}.methods entries must be strings"))?;
                    let method = HttpMethod::parse(tok)
                        .ok_or_else(|| format!("{ctx}.methods: unsupported method `{tok}`"))?;
                    methods.insert(method);
                }
                Ok(ParsedEntry::Runtime(
                    Grant::FetchMethods { target, methods },
                    None,
                ))
            } else {
                let grant = match target {
                    FetchTarget::Origin(o) => Grant::Fetch(o),
                    FetchTarget::Subdomains(o) => Grant::FetchSubdomains(o),
                    FetchTarget::Scheme(s) => Grant::FetchScheme(s),
                    FetchTarget::LocalNetwork { loopback } => Grant::FetchLocalNetwork { loopback },
                };
                Ok(ParsedEntry::Runtime(grant, None))
            }
        }
        "net.websocket" => {
            deny_unknown_keys(obj, &["cap", "target"], ctx)?;
            let target_val = obj
                .get("target")
                .ok_or_else(|| format!("{ctx}: missing `target`"))?;
            let grant = parse_ws_target(target_val, &format!("{ctx}.target"))?;
            Ok(ParsedEntry::Runtime(grant, None))
        }
        "fs.read" | "fs.write" | "sqlite.open" => {
            deny_unknown_keys(obj, &["cap", "path"], ctx)?;
            let raw = require_str(obj, "path", ctx)?;
            if raw.chars().any(char::is_control) {
                return Err(format!("{ctx}.path contains control characters"));
            }
            let prefix = PathPrefix::new(raw)
                .ok_or_else(|| format!("{ctx}.path `{raw}` must be an absolute, resolved path"))?;
            namespace_refusal(cap, &prefix).map_err(|e| format!("{ctx}.path: {e}"))?;
            let grant = match cap {
                "fs.read" => Grant::FsRead(prefix),
                "fs.write" => Grant::FsWrite(prefix),
                _ => Grant::SqliteOpen(prefix),
            };
            Ok(ParsedEntry::Runtime(grant, None))
        }
        "env.read" => {
            deny_unknown_keys(obj, &["cap", "name"], ctx)?;
            let name = require_str(obj, "name", ctx)?;
            if name.is_empty() || name.contains('=') || name.chars().any(char::is_control) {
                return Err(format!("{ctx}.name `{name}` is invalid"));
            }
            Ok(ParsedEntry::Runtime(Grant::EnvRead(name.to_string()), None))
        }
        "secret.keep" => {
            deny_unknown_keys(obj, &["cap", "name", "presence"], ctx)?;
            let name = require_str(obj, "name", ctx)?;
            if !valid_name(name) {
                return Err(format!(
                    "{ctx}.name `{name}` is not a valid secret name ([a-z0-9._-]{{1,64}})"
                ));
            }
            if name.starts_with(PRESENCE_PREFIX) {
                return Err(format!(
                    "{ctx}.name `{name}` uses reserved prefix `{PRESENCE_PREFIX}`"
                ));
            }
            let presence = match obj.get("presence") {
                Some(v) => Some(parse_presence_object(v, &format!("{ctx}.presence"))?),
                None => None,
            };
            Ok(ParsedEntry::Runtime(
                Grant::SecretKeep(name.to_string()),
                presence,
            ))
        }
        "storage.kv" => {
            deny_unknown_keys(obj, &["cap", "scope"], ctx)?;
            let scope = require_str(obj, "scope", ctx)?;
            if !valid_name(scope) {
                return Err(format!(
                    "{ctx}.scope `{scope}` is not a valid kv scope ([a-z0-9._-]{{1,64}})"
                ));
            }
            Ok(ParsedEntry::Runtime(
                Grant::StorageKv(scope.to_string()),
                None,
            ))
        }
        "native.module" => {
            deny_unknown_keys(obj, &["cap", "module", "ops"], ctx)?;
            let module = require_str(obj, "module", ctx)?;
            if !valid_name(module) {
                return Err(format!(
                    "{ctx}.module `{module}` is not a valid module name ([a-z0-9._-]{{1,64}})"
                ));
            }
            let ops = if let Some(ops_val) = obj.get("ops") {
                let arr = ops_val
                    .as_array()
                    .ok_or_else(|| format!("{ctx}.ops must be an array"))?;
                if arr.is_empty() {
                    return Err(format!("{ctx}.ops must not be empty"));
                }
                let mut set = BTreeSet::new();
                for item in arr {
                    let op = item
                        .as_str()
                        .ok_or_else(|| format!("{ctx}.ops entries must be strings"))?;
                    if !(1..=64).contains(&op.len())
                        || !op
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
                    {
                        return Err(format!("{ctx}.ops contains invalid op name `{op}`"));
                    }
                    set.insert(op.to_string());
                }
                Some(set)
            } else {
                None
            };
            Ok(ParsedEntry::Runtime(
                Grant::NativeModule {
                    module: module.to_string(),
                    ops,
                },
                None,
            ))
        }
        other if other.starts_with("device.") || other.starts_with("runtime.") => {
            if !allow_runner_entitlements {
                return Err(format!(
                    "{ctx}: runner entitlement `{other}` cannot be granted to packages"
                ));
            }
            deny_unknown_keys(obj, &["cap", "target"], ctx)?;
            let target = require_str(obj, "target", ctx)?;
            if target.is_empty() || target.chars().any(char::is_control) {
                return Err(format!("{ctx}.target `{target}` is invalid"));
            }
            Ok(ParsedEntry::Runner(RunnerEntitlement {
                cap: other.to_string(),
                target: target.to_string(),
            }))
        }
        other => Err(format!("{ctx}: unknown capability `{other}`")),
    }
}

fn parse_fetch_target(val: &Value, ctx: &str) -> Result<FetchTarget, String> {
    let obj = val
        .as_object()
        .ok_or_else(|| format!("{ctx}: target must be a JSON object"))?;
    let kind = require_str(obj, "kind", ctx)?;
    match kind {
        "origin" => {
            deny_unknown_keys(obj, &["kind", "origin"], ctx)?;
            let raw = require_str(obj, "origin", ctx)?;
            if raw.contains('@') {
                return Err(format!("{ctx}: `{raw}` must not contain userinfo"));
            }
            if raw.contains('*') {
                return Err(format!("{ctx}: `*` requires kind `subdomains`"));
            }
            let parsed =
                origin_grant(raw, false).map_err(|e| format!("{ctx}: bad origin `{raw}`: {e}"))?;
            if !matches!(parsed.scheme.as_str(), "http" | "https") {
                return Err(format!(
                    "{ctx}: `net.fetch` origin requires `http` or `https`"
                ));
            }
            Ok(FetchTarget::Origin(parsed))
        }
        "subdomains" => {
            deny_unknown_keys(obj, &["kind", "origin"], ctx)?;
            let raw = require_str(obj, "origin", ctx)?;
            if raw.contains('@') {
                return Err(format!("{ctx}: `{raw}` must not contain userinfo"));
            }
            let suffix =
                subdomains(raw).map_err(|e| format!("{ctx}: bad subdomains `{raw}`: {e}"))?;
            if !matches!(suffix.scheme.as_str(), "http" | "https") {
                return Err(format!(
                    "{ctx}: `net.fetch` subdomains require `http` or `https`"
                ));
            }
            Ok(FetchTarget::Subdomains(suffix))
        }
        "scheme" => {
            deny_unknown_keys(obj, &["kind", "scheme"], ctx)?;
            let raw = require_str(obj, "scheme", ctx)?;
            let normalized = raw.strip_suffix(':').unwrap_or(raw).to_ascii_lowercase();
            if !matches!(normalized.as_str(), "http" | "https") {
                return Err(format!(
                    "{ctx}: `net.fetch` scheme must be `http:` or `https:`"
                ));
            }
            Ok(FetchTarget::Scheme(normalized))
        }
        "localNetwork" => {
            deny_unknown_keys(obj, &["kind", "loopback"], ctx)?;
            let loopback = match obj.get("loopback") {
                None => false,
                Some(v) => v
                    .as_bool()
                    .ok_or_else(|| format!("{ctx}.loopback must be a boolean"))?,
            };
            Ok(FetchTarget::LocalNetwork { loopback })
        }
        other => Err(format!("{ctx}: unknown target kind `{other}`")),
    }
}

fn parse_ws_target(val: &Value, ctx: &str) -> Result<Grant, String> {
    let obj = val
        .as_object()
        .ok_or_else(|| format!("{ctx}: target must be a JSON object"))?;
    let kind = require_str(obj, "kind", ctx)?;
    match kind {
        "origin" => {
            deny_unknown_keys(obj, &["kind", "origin"], ctx)?;
            let raw = require_str(obj, "origin", ctx)?;
            if raw.contains('@') {
                return Err(format!("{ctx}: `{raw}` must not contain userinfo"));
            }
            if raw.contains('*') {
                return Err(format!("{ctx}: `*` requires kind `subdomains`"));
            }
            let parsed =
                origin_grant(raw, false).map_err(|e| format!("{ctx}: bad origin `{raw}`: {e}"))?;
            if !matches!(parsed.scheme.as_str(), "ws" | "wss") {
                return Err(format!(
                    "{ctx}: `net.websocket` origin requires `ws` or `wss`"
                ));
            }
            Ok(Grant::WebSocket(parsed))
        }
        "subdomains" => {
            deny_unknown_keys(obj, &["kind", "origin"], ctx)?;
            let raw = require_str(obj, "origin", ctx)?;
            if raw.contains('@') {
                return Err(format!("{ctx}: `{raw}` must not contain userinfo"));
            }
            let suffix =
                subdomains(raw).map_err(|e| format!("{ctx}: bad subdomains `{raw}`: {e}"))?;
            if !matches!(suffix.scheme.as_str(), "ws" | "wss") {
                return Err(format!(
                    "{ctx}: `net.websocket` subdomains require `ws` or `wss`"
                ));
            }
            Ok(Grant::WebSocketSubdomains(suffix))
        }
        "scheme" => {
            deny_unknown_keys(obj, &["kind", "scheme"], ctx)?;
            let raw = require_str(obj, "scheme", ctx)?;
            let normalized = raw.strip_suffix(':').unwrap_or(raw).to_ascii_lowercase();
            if !matches!(normalized.as_str(), "ws" | "wss") {
                return Err(format!(
                    "{ctx}: `net.websocket` scheme must be `ws:` or `wss:`"
                ));
            }
            Ok(Grant::WebSocketScheme(normalized))
        }
        "localNetwork" => {
            deny_unknown_keys(obj, &["kind", "loopback"], ctx)?;
            let loopback = match obj.get("loopback") {
                None => false,
                Some(v) => v
                    .as_bool()
                    .ok_or_else(|| format!("{ctx}.loopback must be a boolean"))?,
            };
            Ok(Grant::WebSocketLocalNetwork { loopback })
        }
        other => Err(format!("{ctx}: unknown target kind `{other}`")),
    }
}

fn parse_presence_object(val: &Value, ctx: &str) -> Result<Presence, String> {
    let obj = val
        .as_object()
        .ok_or_else(|| format!("{ctx} must be a JSON object"))?;
    deny_unknown_keys(obj, &["policy", "optional", "platform"], ctx)?;
    let policy = require_str(obj, "policy", ctx)?;
    let mut words: Vec<String> = vec![policy.to_string()];
    if let Some(opt) = obj.get("optional") {
        let b = opt
            .as_bool()
            .ok_or_else(|| format!("{ctx}.optional must be a boolean"))?;
        if b {
            words.push("optional".to_string());
        }
    }
    if let Some(plat) = obj.get("platform") {
        let arr = plat
            .as_array()
            .ok_or_else(|| format!("{ctx}.platform must be an array"))?;
        for item in arr {
            let s = item
                .as_str()
                .ok_or_else(|| format!("{ctx}.platform entries must be strings"))?;
            words.push(s.to_string());
        }
    }
    let refs: Vec<&str> = words.iter().map(String::as_str).collect();
    presence_words(&refs)
        .map_err(|e| format!("{ctx}: {e}"))?
        .ok_or_else(|| format!("{ctx}: presence policy missing"))
}

fn parse_limits_map(val: &Value, ctx: &str) -> Result<BTreeMap<String, CarrierBudgetSpec>, String> {
    let obj = val
        .as_object()
        .ok_or_else(|| format!("{ctx} must be a JSON object"))?;
    let mut out = BTreeMap::new();
    for (family, spec_val) in obj {
        let spec_obj = spec_val
            .as_object()
            .ok_or_else(|| format!("{ctx}.{family} must be a JSON object"))?;
        let fctx = format!("{ctx}.{family}");
        deny_unknown_keys(
            spec_obj,
            &[
                "maxCalls",
                "maxRequestBytes",
                "maxResponseBytes",
                "maxBytesOut",
                "maxConcurrent",
            ],
            &fctx,
        )?;
        let opt_u64 = |key: &str| -> Result<Option<u64>, String> {
            match spec_obj.get(key) {
                None => Ok(None),
                Some(v) => v
                    .as_u64()
                    .map(Some)
                    .ok_or_else(|| format!("{fctx}.{key} must be a non-negative integer")),
            }
        };
        let max_concurrent = match opt_u64("maxConcurrent")? {
            None => None,
            Some(v) => Some(
                u32::try_from(v).map_err(|_| format!("{fctx}.maxConcurrent exceeds u32::MAX"))?,
            ),
        };
        let spec = CarrierBudgetSpec {
            max_calls: opt_u64("maxCalls")?,
            max_request_bytes: opt_u64("maxRequestBytes")?,
            max_response_bytes: opt_u64("maxResponseBytes")?,
            max_bytes_out: opt_u64("maxBytesOut")?,
            max_concurrent,
        };
        spec.validate_for(family)
            .map_err(|error| format!("{fctx}: {error}"))?;
        out.insert(family.clone(), spec);
    }
    Ok(out)
}
