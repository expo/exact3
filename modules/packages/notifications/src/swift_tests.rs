//! Runs the iOS adapter's tap routing on macOS, where `UserNotifications` compiles too. A
//! notification center double stands in for the app's center, which a test process lacks.

use crate::schema;
use exact_module_schema::codegen::generate_swift6;
use std::path::{Path, PathBuf};
use std::process::Command;

const ADAPTER: &str = include_str!("../swift/ExactNotifications.swift");

const PROBE: &str = r#"
import ExactModules
import Foundation
import UserNotifications

final class Center: ExactNotificationCenter, @unchecked Sendable {
  weak var delegate: (any UNUserNotificationCenterDelegate)?
  func add(_ request: UNNotificationRequest) async throws {}
  func removePendingNotificationRequests(withIdentifiers identifiers: [String]) {}
  func removeDeliveredNotifications(withIdentifiers identifiers: [String]) {}
}

final class Taps: @unchecked Sendable {
  let lock = NSLock()
  var taps: [ExactNotificationTap] = []
}

@main
struct Probe {
  @MainActor
  static func main() async {
    let center = Center()
    let taps = Taps()
    let session = ExactNotificationsSession(
      sessionId: 7, generation: 1, allowedSchemes: ["https"], allowedHosts: ["example.com"],
      center: center, onTap: { tap in taps.lock.withLock { taps.taps.append(tap) } })

    // The response arrives in the same main-actor turn that created the session.
    guard let router = center.delegate as? ExactNotificationsCenterRouter else {
      fatalError("no route was installed when the session was returned")
    }
    let url = "https://example.com/item/1"
    let routed = router.deliverTap(
      identifier: session.scopedIdentifier(for: "r1"),
      actionId: UNNotificationDefaultActionIdentifier,
      userInfo: ["exact.tapUrl": url])
    precondition(routed, "the tap was not routed to the session")
    let expected = ExactNotificationTap(
      notificationId: "r1", actionId: UNNotificationDefaultActionIdentifier, tapUrl: url)
    precondition(taps.lock.withLock { taps.taps } == [expected], "taps: \(taps.taps)")

    // The last session out restores the prior delegate; its taps stop.
    await session.destroy().value
    precondition(center.delegate == nil, "the router outlived its last session")
    precondition(
      !router.deliverTap(
        identifier: session.scopedIdentifier(for: "r2"), actionId: "a", userInfo: [:]),
      "a destroyed session still received a tap")
    print("ok")
  }
}
"#;

fn run(dir: &Path, args: &[&str]) -> Result<(), String> {
    let out = Command::new("xcrun")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("xcrun is required on macOS to run the Swift adapter probe");
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{args:?} failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

/// Compiles `adapter` with the generated interface and the runtime, runs the probe, and
/// returns its failure report.
fn run_probe(adapter: &str, tag: &str) -> Result<(), String> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let runtime = root.join("../../apple-runtime/ExactModules.swift");
    let tmp = std::env::temp_dir().join(format!("exact-notif-probe-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let stub = generate_swift6(&schema(), "local", "ExactModules").unwrap();
    std::fs::write(tmp.join("Stub.swift"), stub.content).unwrap();
    std::fs::write(tmp.join("Adapter.swift"), adapter).unwrap();
    std::fs::write(tmp.join("Probe.swift"), PROBE).unwrap();
    let result = run(
        &tmp,
        &[
            "swiftc",
            "-swift-version",
            "6",
            "-warnings-as-errors",
            "-parse-as-library",
            "-emit-library",
            "-static",
            "-emit-module",
            "-module-name",
            "ExactModules",
            "-o",
            "libExactModules.a",
            runtime.to_str().unwrap(),
        ],
    )
    .and_then(|()| {
        run(
            &tmp,
            &[
                "swiftc",
                "-swift-version",
                "6",
                "-warnings-as-errors",
                "-parse-as-library",
                "-I",
                ".",
                "-L",
                ".",
                "-lExactModules",
                "Stub.swift",
                "Adapter.swift",
                "Probe.swift",
                "-o",
                "probe",
            ],
        )
    })
    .and_then(|()| {
        let out = Command::new(tmp.join("probe")).output().unwrap();
        if out.status.success() && out.stdout == b"ok\n" {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    });
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

#[test]
#[ignore = "hourly: compiles ExactNotifications.swift with swiftc"]
fn ios_tap_reaches_a_session_delivered_right_after_initialization() {
    assert_eq!(run_probe(ADAPTER, "real"), Ok(()));

    // Seeded: the join posted to a later main-actor turn misses the cold-launch tap.
    let anchor = "self.router = ExactNotificationsCenterRouter.attach(proxy, to: center)";
    assert_eq!(ADAPTER.matches(anchor).count(), 1);
    let deferred = ADAPTER.replace(
        anchor,
        "Task { @MainActor in _ = ExactNotificationsCenterRouter.attach(proxy, to: center) }",
    );
    let err = run_probe(&deferred, "deferred").unwrap_err();
    assert!(
        err.contains("no route was installed when the session was returned"),
        "{err}"
    );
}
