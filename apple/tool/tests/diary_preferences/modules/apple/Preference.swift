import Darwin
import Foundation
import SQLite3
import UIKit

let exactModule: ExactModule.Type = PreferenceModule.self

final class PreferenceModule: ExactModule {
  override class var views: [String: ExactNativeFactory] {
    [
      "diary-preference": ExactNativeFactory(for: Self.self) { _, props, events in
        let instance = PreferenceView(events: events)
        instance.setProps(props)
        return instance
      }
    ]
  }
}

private final class PreferenceView: ExactNativeInstance {
  private let label = UILabel()
  private var applied: String?
  override var view: UIView { label }

  override func setProps(_ props: [String: String]) {
    guard let mode = props["mode"], mode != applied else { return }
    applied = mode
    do {
      label.text = try preference(mode) ? "Preference on" : "Preference off"
      if mode == "enable" || mode == "disable" { events.message(mode) }
    } catch {
      let failure = error as NSError
      label.text = "Preference unavailable (\(failure.domain) \(failure.code))"
    }
  }

  private func preference(_ mode: String) throws -> Bool {
    let support = try FileManager.default.url(
      for: .applicationSupportDirectory, in: .userDomainMask,
      appropriateFor: nil, create: true
    )
    // Foundation can present the physical iOS container with its shorter system alias.
    guard let root = support.withUnsafeFileSystemRepresentation({ realpath($0, nil) }) else {
      throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno))
    }
    defer { free(root) }
    let path = String(cString: root) + "/preference.sqlite"
    var db: OpaquePointer?
    let opened = sqlite3_open_v2(
      path, &db, SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE | SQLITE_OPEN_NOFOLLOW, nil)
    defer { sqlite3_close(db) }
    func check(_ code: Int32, _ expected: Int32 = SQLITE_OK) throws {
      if code != expected { throw NSError(domain: "SQLite", code: Int(code)) }
    }
    try check(opened)
    try check(
      sqlite3_exec(
        db,
        "CREATE TABLE IF NOT EXISTS preference (id INTEGER PRIMARY KEY, enabled INTEGER NOT NULL)",
        nil, nil, nil))
    switch mode {
    case "enable", "disable":
      let enabled = mode == "enable" ? 1 : 0
      try check(
        sqlite3_exec(db, "INSERT OR REPLACE INTO preference VALUES (1, \(enabled))", nil, nil, nil))
    default: break
    }
    var query: OpaquePointer?
    try check(
      sqlite3_prepare_v2(
        db, "SELECT COALESCE((SELECT enabled FROM preference WHERE id=1),0)", -1, &query, nil))
    defer { sqlite3_finalize(query) }
    try check(sqlite3_step(query), SQLITE_ROW)
    return sqlite3_column_int(query, 0) == 1
  }
}
