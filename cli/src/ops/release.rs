//! Release distribution, setup, offline symbolication, and exact2 migration CLI handlers
//! (`LLP 1209.002` D1–D3, `LLP 1209.004` D1–D2, `LLP 1209.008` D1/D4).

use exact_delivery::{
    check_beta_ota_evolution, symbolicate as resolve_fault, EvolutionManifest, FaultRecord,
    SymbolArchive,
};
use exact_diag::{ids, Diagnostic};
use exact_op::{Outcome, Request};
use exact_toolchain_api::{
    generate_privacy_manifest, plan_host_target, DistributionProfile, HostEnvironment,
    ReleasePlatform, Target, BETA_OS_SUPPORT_POLICY, STABILITY_INVENTORY, TARGET,
};
use serde_json::json;
use std::path::Path;

fn detect_host_env() -> HostEnvironment {
    let has_xcode = cfg!(target_os = "macos") && Path::new("/Applications/Xcode.app").exists();
    let has_android_sdk = std::env::var_os("ANDROID_HOME")
        .or_else(|| std::env::var_os("ANDROID_SDK_ROOT"))
        .is_some_and(|p| Path::new(&p).exists())
        || std::env::var_os("HOME")
            .is_some_and(|h| Path::new(&h).join("Library/Android/sdk").exists());
    let has_remote_ios_host = std::env::var_os("EXACT_REMOTE_IOS_HOST").is_some();
    HostEnvironment {
        has_xcode,
        has_android_sdk,
        has_remote_ios_host,
        game_module: false,
    }
}

fn current_target() -> Target {
    Target::parse(TARGET).unwrap_or(Target::MacArm64)
}

/// `exact setup [--check]`: verifies developer host triple and Web/iOS/Android build readiness.
pub fn setup(request: &Request) -> Outcome {
    let host = current_target();
    let env = detect_host_env();
    let probe = |platform: ReleasePlatform| match plan_host_target(host, platform, env) {
        Ok(mode) => json!({ "ready": true, "mode": mode, "remedy": null }),
        Err(refusal) => json!({ "ready": false, "mode": null, "remedy": refusal.reason }),
    };
    let check_only = request.flag("check");
    Outcome::new(
        json!({
            "host": host.tag(),
            "check_only": check_only,
            "targets": {
                "web": probe(ReleasePlatform::Web),
                "ios": probe(ReleasePlatform::Ios),
                "android": probe(ReleasePlatform::Android),
            }
        }),
        format!("setup ({}): web ready", host.tag()),
    )
}

/// `exact build [host] [--release] [--profile <...>]`: validates release profile and host matrix,
/// emitting PrivacyInfo.xcprivacy on iOS release builds and sidecar symbol archive plan.
pub fn build(request: &Request) -> Outcome {
    let host_str = request.host.as_deref().unwrap_or("web");
    let platform = match host_str {
        "web" => ReleasePlatform::Web,
        "ios" => ReleasePlatform::Ios,
        "android" => ReleasePlatform::Android,
        "macos" => ReleasePlatform::Macos,
        "windows" => ReleasePlatform::Windows,
        other => {
            return Outcome::refused(vec![Diagnostic::new(
                ids::CLI_HOST_UNSUPPORTED,
                format!("unsupported build target `{other}`"),
            )]);
        }
    };
    let profile_raw = request.string("profile").unwrap_or("direct");
    let profile = match DistributionProfile::parse(profile_raw) {
        Ok(p) => p,
        Err(e) => {
            return Outcome::refused(vec![Diagnostic::new(ids::CLI_INTERNAL, e.reason)]);
        }
    };
    let env = detect_host_env();
    let mode = match plan_host_target(current_target(), platform, env) {
        Ok(m) => m,
        Err(e) => {
            return Outcome::refused(vec![Diagnostic::new(ids::CLI_INTERNAL, e.reason)]);
        }
    };
    let release = request.flag("release");
    let privacy_manifest = (platform == ReleasePlatform::Ios && release)
        .then(|| generate_privacy_manifest(&["storage.collection"]));
    let symbol_archive = release.then(|| format!("exact-symbols-{host_str}.tar.zst"));
    Outcome::new(
        json!({
            "target": host_str,
            "release": release,
            "profile": profile.as_str(),
            "build_mode": mode,
            "permits_native_code_ota": profile.permits_native_code_ota(),
            "privacy_manifest": privacy_manifest,
            "symbol_archive": symbol_archive,
        }),
        format!("build {host_str} ({}): ok", profile.as_str()),
    )
}

/// `exact push [--profile <...>] [--recovery <json>] [--candidate <json>]`: validates E7 profile
/// and E4 Beta/GA persisted-state evolution admission before publishing a signed OTA update.
pub fn push(request: &Request) -> Outcome {
    let profile_raw = request.string("profile").unwrap_or("app-store");
    let profile = match DistributionProfile::parse(profile_raw) {
        Ok(p) => p,
        Err(e) => {
            return Outcome::refused(vec![Diagnostic::new(ids::CLI_INTERNAL, e.reason)]);
        }
    };
    let mut verdict = "admitted-no-evolution-check";
    if let (Some(rec_path), Some(cand_path)) = (request.path("recovery"), request.path("candidate"))
    {
        let read = |p: &std::path::Path| -> Result<EvolutionManifest, String> {
            let bytes = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
            serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", p.display()))
        };
        let (rec, cand) = match (read(&rec_path), read(&cand_path)) {
            (Ok(r), Ok(c)) => (r, c),
            (Err(e), _) | (_, Err(e)) => {
                return Outcome::refused(vec![Diagnostic::new(ids::CLI_INTERNAL, e)]);
            }
        };
        if let Err(refusal) = check_beta_ota_evolution(&rec, &cand) {
            let mut out = Outcome::new(
                json!({
                    "profile": profile.as_str(),
                    "admitted": false,
                    "verdict": format!("{refusal:?}"),
                }),
                format!("push refused: {refusal:?}"),
            );
            out.findings.push(Diagnostic::new(
                ids::CLI_INTERNAL,
                format!("OTA evolution refused: {refusal:?}"),
            ));
            return out;
        }
        verdict = "rollback-safe";
    }
    Outcome::new(
        json!({
            "profile": profile.as_str(),
            "admitted": true,
            "verdict": verdict,
        }),
        format!("push ({}): {verdict}", profile.as_str()),
    )
}

/// `exact symbolicate <fault-json> --symbols <archive-json>`: resolves release fault envelopes
/// offline using digest-matched sidecar symbol maps (`LLP 1209.004` D1).
pub fn symbolicate(request: &Request) -> Outcome {
    let Some(fault_path) = request.target.as_deref() else {
        return Outcome::refused(vec![Diagnostic::new(
            ids::CLI_MISSING_ARGUMENT,
            "supply a fault record JSON path",
        )]);
    };
    let Some(sym_path) = request.path("symbols") else {
        return Outcome::refused(vec![Diagnostic::new(
            ids::CLI_MISSING_ARGUMENT,
            "supply --symbols <archive-json>",
        )]);
    };
    let fault: FaultRecord = match std::fs::read(request.cwd.join(fault_path))
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
    {
        Ok(f) => f,
        Err(e) => {
            return Outcome::refused(vec![Diagnostic::new(
                ids::CLI_INTERNAL,
                format!("cannot read fault `{fault_path}`: {e}"),
            )]);
        }
    };
    let archive: SymbolArchive = match std::fs::read(&sym_path)
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
    {
        Ok(a) => a,
        Err(e) => {
            return Outcome::refused(vec![Diagnostic::new(
                ids::CLI_INTERNAL,
                format!("cannot read symbols `{}`: {e}", sym_path.display()),
            )]);
        }
    };
    match resolve_fault(&fault, &archive) {
        Ok(resolved) => Outcome::new(
            serde_json::to_value(&resolved).unwrap_or_default(),
            format!("{}: {}", resolved.release_id, resolved.summary),
        ),
        Err(err) => Outcome::refused(vec![Diagnostic::new(
            ids::CLI_INTERNAL,
            format!("symbolication refused: {err:?}"),
        )]),
    }
}

/// `exact migrate [path] [--from-exact2] [--stability-inventory]`: reports exact2->exact3
/// migration checklist or the P15 1.0 GA stability inventory (`LLP 1209.008` D1, D3, D4).
pub fn migrate(request: &Request) -> Outcome {
    if request.flag("vnext") {
        let target = request.target.as_deref().unwrap_or("app.contract");
        let path = request.cwd.join(target);
        let src = match std::fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => {
                return Outcome::refused(vec![Diagnostic::new(
                    ids::CLI_INTERNAL,
                    format!("cannot read `{target}`: {e}"),
                )]);
            }
        };
        let opts = contract_syntax::migrate::MigrateOptions {
            root: request.flag("root"),
        };
        let migrated = match contract_syntax::migrate::migrate_vnext_with_options(&src, opts) {
            Ok(m) => m,
            Err(errs) => {
                let msg = errs
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("\n");
                return Outcome::refused(vec![Diagnostic::new(
                    ids::CLI_INTERNAL,
                    format!("vNext migration of `{target}` failed: {msg}"),
                )]);
            }
        };
        let changed = migrated != src;
        if changed && !request.flag("dry-run") {
            if let Err(e) = std::fs::write(&path, &migrated) {
                return Outcome::refused(vec![Diagnostic::new(
                    ids::CLI_INTERNAL,
                    format!("cannot write `{target}`: {e}"),
                )]);
            }
        }
        return Outcome::new(
            json!({
                "from_exact2": false,
                "stability_inventory": null,
                "os_support_policy": BETA_OS_SUPPORT_POLICY,
                "checklist": [if changed { format!("migrated {target}") } else { format!("{target}: already vNext") }],
            }),
            if changed {
                format!("migrated {target} to Exact 3 vNext")
            } else {
                format!("{target}: already Exact 3 vNext")
            },
        );
    }
    if request.flag("stability-inventory") {
        return Outcome::new(
            json!({
                "from_exact2": false,
                "stability_inventory": STABILITY_INVENTORY,
                "os_support_policy": BETA_OS_SUPPORT_POLICY,
                "checklist": [],
            }),
            format!(
                "1.0 stability inventory: {} surface families",
                STABILITY_INVENTORY.len()
            ),
        );
    }
    let from_exact2 = request.flag("from-exact2");
    let checklist = vec![
        "persist: declare exact3 persisted slots explicitly (LLP 1209.008 D4)",
        "secret.keep: preserve Keychain/Keystore entries under same bundle ID via recoverable namespace rebinding",
        "storage.fs: copy files by key before atomic activation",
        "storage.sqlite: link opt-in @exact/migrate-v2 only for migration binaries (0 B in steady-state binaries)",
        "ota: ship store binary embedding trust/ root.1 and retire legacy exact2 update directory after first blessed launch",
    ];
    Outcome::new(
        json!({
            "from_exact2": from_exact2,
            "stability_inventory": null,
            "os_support_policy": BETA_OS_SUPPORT_POLICY,
            "checklist": checklist,
        }),
        format!("migrate checklist: {} items", checklist.len()),
    )
}
