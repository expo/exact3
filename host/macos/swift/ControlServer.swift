import AppKit
import Foundation

/// Interactive CLI session socket server for `exact open macos /` -> `show` -> `press` -> `type`
/// -> `close` (`LLP 1252` Slice 2). Speaks newline-delimited JSON commands over an `AF_UNIX`
/// domain socket supplied via `--exact-control-socket <path>` without touching any global state (`P12`).
final class MacControlServer {
  private weak var host: SessionView?
  private let socketPath: String
  private var listenFd: Int32 = -1
  private var acceptSource: DispatchSourceRead?

  init(socketPath: String, host: SessionView) {
    self.socketPath = socketPath
    self.host = host
  }

  deinit {
    stop()
  }

  func start() {
    unlink(socketPath)
    let fd = socket(AF_UNIX, SOCK_STREAM, 0)
    guard fd >= 0 else { return }
    var addr = sockaddr_un()
    addr.sun_family = sa_family_t(AF_UNIX)
    let maxLen = MemoryLayout.size(ofValue: addr.sun_path)
    let bytes = Array(socketPath.utf8)
    guard bytes.count < maxLen else {
      close(fd)
      return
    }
    withUnsafeMutablePointer(to: &addr.sun_path) { ptr in
      let raw = UnsafeMutableRawPointer(ptr).assumingMemoryBound(to: UInt8.self)
      for i in 0..<bytes.count { raw[i] = bytes[i] }
      raw[bytes.count] = 0
    }
    let len = socklen_t(MemoryLayout<sockaddr_un>.size)
    let bound = withUnsafePointer(to: &addr) {
      $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
        Darwin.bind(fd, $0, len)
      }
    }
    guard bound == 0, listen(fd, 8) == 0 else {
      close(fd)
      return
    }
    listenFd = fd
    let src = DispatchSource.makeReadSource(fileDescriptor: fd, queue: .main)
    src.setEventHandler { [weak self] in
      self?.acceptClient()
    }
    src.resume()
    acceptSource = src
  }

  func stop() {
    acceptSource?.cancel()
    acceptSource = nil
    if listenFd >= 0 {
      close(listenFd)
      listenFd = -1
    }
    unlink(socketPath)
  }

  private func acceptClient() {
    guard listenFd >= 0 else { return }
    let clientFd = accept(listenFd, nil, nil)
    guard clientFd >= 0 else { return }
    var buf = [UInt8](repeating: 0, count: 65_536)
    let n = read(clientFd, &buf, buf.count)
    let reply: [String: Any]
    if n > 0, let data = Data(bytes: buf, count: n) as Data?,
      let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
    {
      reply = handleCommand(json)
    } else {
      reply = ["ok": false, "error": "invalid request"]
    }
    if var out = try? JSONSerialization.data(withJSONObject: reply, options: [.sortedKeys]) {
      out.append(0x0A)
      out.withUnsafeBytes { ptr in
        if let base = ptr.baseAddress {
          _ = write(clientFd, base, ptr.count)
        }
      }
    }
    close(clientFd)
  }

  private func handleCommand(_ cmd: [String: Any]) -> [String: Any] {
    guard let host else { return ["ok": false, "error": "host closed"] }
    let op = (cmd["op"] as? String) ?? ""
    switch op {
    case "ping":
      return ["ok": true, "host": "macos"]
    case "open":
      let url = (cmd["url"] as? String) ?? "/"
      if let session = host.session {
        let bytes = Array(url.utf8)
        let ok = bytes.withUnsafeBufferPointer {
          exact_session_open(session, $0.baseAddress, $0.count)
        }
        if ok { host.take() }
        return showPayload(host, ok: ok)
      }
      return ["ok": false, "error": "session not ready"]
    case "show":
      return showPayload(host, ok: true)
    case "press":
      guard let testId = cmd["testId"] as? String,
        let id = host.testIds.first(where: { $0.value == testId })?.key
      else {
        return ["ok": false, "error": "unknown testId"]
      }
      let ok = host.performAccessiblePress(id)
      return showPayload(host, ok: ok)
    case "type":
      guard let testId = cmd["testId"] as? String,
        let value = cmd["text"] as? String,
        let id = host.testIds.first(where: { $0.value == testId })?.key,
        let session = host.session, let snapshot = host.snapshot, let node = snapshot.node(id)
      else {
        return ["ok": false, "error": "unknown field testId"]
      }
      let target = ExactSceneTarget(
        revision: snapshot.header.revision, node: id, generation: node.generation)
      let ok = postAppText(session, target, value, snapshot)
      if ok { host.take() }
      return showPayload(host, ok: ok)
    case "back":
      let ok = host.performNavigationBack()
      return showPayload(host, ok: ok)
    case "close":
      DispatchQueue.main.asyncAfter(deadline: .now() + 0.02) {
        NSApp.terminate(nil)
      }
      return ["ok": true]
    default:
      return ["ok": false, "error": "unknown op \(op)"]
    }
  }

  private func showPayload(_ host: SessionView, ok: Bool) -> [String: Any] {
    let url = host.session.map { s in stringBytes { exact_session_url(s, $0) } } ?? "/"
    let texts = (host.snapshot?.all ?? []).compactMap { id -> String? in
      guard let t = host.snapshot?.text(id), !t.isEmpty else { return nil }
      return t
    }
    return [
      "ok": ok,
      "url": url,
      "revision": host.snapshot?.header.revision ?? 0,
      "view_count": host.views.count,
      "texts": texts,
    ]
  }
}
