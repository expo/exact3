//! Offline publisher boundary (LLP 1265.000 D2). Embed the worker-independent
//! script so an installed CLI never searches the app for executable tooling.

use super::{usage, Diagnostic, DistributionProfile, Outcome, ReleasePlatform, Request};
use exact_diag::ids;
use serde_json::{json, Value};
use std::process::Command;

const PUBLISHER: &str = include_str!("../../../toolchain/mobile_release.py");

pub fn publish(request: &Request) -> Outcome {
    match request.host {
        Some("ios") => export(request, ReleasePlatform::Ios, DistributionProfile::AppStore),
        Some("android") => export(request, ReleasePlatform::Android, DistributionProfile::Play),
        _ => usage("Choose ios or android."),
    }
}

fn inspection(host: &str, profile: &str, store: Value) -> Outcome {
    let mut text = format!("{host} {profile} signing prerequisites");
    if store["ready"] == true {
        text.push_str(" available. Use --out with the same approved input to export.");
    } else {
        for reason in store["blockers"].as_array().into_iter().flatten() {
            if let Some(reason) = reason.as_str() {
                text.push_str(&format!("\n  {reason}"));
            }
        }
    }
    Outcome::new(
        json!({"target":host, "profile":profile, "state":"inspection", "signed":false, "store":store}),
        text,
    )
}

pub(super) fn export(
    request: &Request,
    platform: ReleasePlatform,
    profile: DistributionProfile,
) -> Outcome {
    let (host, format) = match (platform, profile) {
        (ReleasePlatform::Ios, DistributionProfile::AppStore) => ("ios", "ipa"),
        (ReleasePlatform::Android, DistributionProfile::Play) => ("android", "aab"),
        _ => return usage("--store-input requires ios with app-store or android with play."),
    };
    let build = request.verb == "build";
    let plan = build && request.flag("plan");
    let inspect = !build && request.string("out").is_none();
    let out = request.string("out").unwrap_or("");
    if build
        && (!request.flag("release")
            || request.flag("unsigned")
            || request.flag("allow-unpinned-host-pack")
            || ["sdk", "host-pack", "bundle-id"]
                .iter()
                .any(|k| request.string(k).is_some()))
    {
        return usage(
            "Use --release with --store-input and --expect. Omit development and stamp options.",
        );
    }
    let (root, approval) = match (request.string("store-input"), request.string("expect")) {
        (None, None)
            if inspect
                && request.string("version").is_none()
                && request.string("build-number").is_none() =>
        {
            (std::path::PathBuf::new(), String::new())
        }
        (Some(root), Some(digest))
            if !root.trim().is_empty()
                && digest.len() == 64
                && digest.bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            (request.cwd.join(root), digest.to_ascii_lowercase())
        }
        _ => return usage("Supply both --store-input <directory> and --expect <SHA-256>."),
    };
    if !inspect && !plan && out.trim().is_empty() {
        return usage("Supply a fresh --out directory for local export.");
    }
    let check = super::super::check::check_source(request, "app.contract", false, None);
    if exact_op::Verdict::of(&check.findings, request.flag("strict")) != exact_op::Verdict::Pass {
        return Outcome::refused(check.findings);
    }
    let refuse = |message: String| {
        Outcome::refused(vec![Diagnostic::new(
            ids::BUILD_PRODUCER_UNAVAILABLE,
            message,
        )
        .lost("No store package was published.")])
    };
    let output = Command::new("python3")
        .current_dir(&request.cwd)
        .args(["-I", "-c", PUBLISHER, host])
        .arg(root)
        .arg(&approval)
        .args([
            out,
            request.string("version").unwrap_or(""),
            request.string("build-number").unwrap_or(""),
            if inspect {
                "inspect"
            } else if plan {
                "plan"
            } else {
                "export"
            },
        ])
        .output();
    let output = match output {
        Ok(out) if out.status.success() => out,
        Ok(out) => return refuse(String::from_utf8_lossy(&out.stderr).trim().to_string()),
        Err(_) if inspect && approval.is_empty() => {
            return inspection(
                host,
                profile.as_str(),
                json!({
                    "ready":false,"store_qualified":false,
                    "blockers":["Install Python 3.9 or later on PATH to inspect the publisher."]
                }),
            );
        }
        Err(e) => return refuse(format!("Store export requires Python 3.9 or later. {e}")),
    };
    let Ok(store) = serde_json::from_slice::<Value>(&output.stdout) else {
        return refuse("Invalid publisher response.".to_owned());
    };
    if inspect {
        return inspection(host, profile.as_str(), store);
    }
    let state = if plan { "prepared" } else { "exported" };
    let dir = request.cwd.join(out);
    let mut outcome = Outcome::new(
        json!({
            "target":host, "profile":profile.as_str(), "release":true, "format":format,
            "state":state, "build_mode":"offline", "privacy_manifest":null,
            "permits_native_code_ota":profile.permits_native_code_ota(),
            "plan_digest":store["plan"], "signed":!plan,
            "symbol_archive":(!plan).then(|| dir.join("symbols.zip")),
            "bundle":(!plan).then(|| dir.join(format!("app.{format}"))), "store":store,
        }),
        if plan {
            format!("{host} {format} input prepared. Signing prerequisites unchecked.")
        } else {
            let kind = if store["rehearsal"] == true {
                "rehearsal"
            } else {
                "local"
            };
            format!(
                "{host} {format} {kind} export in {}. Store acceptance unverified.",
                dir.display()
            )
        },
    );
    if let Some(files) = store["files"].as_object() {
        for (name, blob) in files {
            outcome.artifacts.push(exact_op::Artifact {
                path: dir.join(name).display().to_string(),
                bytes: blob["bytes"].as_u64().unwrap_or_default(),
                revision: blob["sha256"].as_str().unwrap_or_default().into(),
            });
        }
        let receipt = dir.join("receipt.json");
        outcome.artifacts.push(exact_op::Artifact {
            bytes: receipt.metadata().map(|m| m.len()).unwrap_or_default(),
            path: receipt.display().to_string(),
            revision: store["receipt_sha256"].as_str().unwrap_or_default().into(),
        });
    }
    outcome
}
