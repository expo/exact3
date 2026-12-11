import AppKit
import Foundation

/// Interactive CLI session socket server for `exact open macos /` -> `show` -> `press` -> `type`
/// -> `close` (`LLP 1252` Slice 2). Speaks newline-delimited JSON commands over an `AF_UNIX`
/// domain socket supplied via `--exact-control-socket <path>` without touching any global state (`P12`).
final class MacControlServer {
  private weak var host: SessionView?
  private let socketPath: String
  private let ioQueue = DispatchQueue(label: "exact.macos.control.io", qos: .userInitiated)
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
    var noSigPipe: Int32 = 1
    _ = setsockopt(
      fd, SOL_SOCKET, SO_NOSIGPIPE, &noSigPipe, socklen_t(MemoryLayout<Int32>.size))
    let flags = fcntl(fd, F_GETFL, 0)
    if flags >= 0 { _ = fcntl(fd, F_SETFL, flags | O_NONBLOCK) }
    var addr = sockaddr_un()
    addr.sun_family = sa_family_t(AF_UNIX)
    let maxLen = MemoryLayout.size(ofValue: addr.sun_path)
    let bytes = Array(socketPath.utf8)
    guard bytes.count < maxLen else {
      fputs(
        "exact-macos control server: socket path length \(bytes.count) exceeds sun_path limit \(maxLen - 1): \(socketPath)\n",
        stderr)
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
      fputs(
        "exact-macos control server: bind/listen failed for \(socketPath): errno=\(errno)\n",
        stderr)
      close(fd)
      return
    }
    listenFd = fd
    let src = DispatchSource.makeReadSource(fileDescriptor: fd, queue: ioQueue)
    src.setEventHandler { [weak self] in
      self?.acceptClient()
    }
    src.setCancelHandler {
      close(fd)
    }
    src.resume()
    acceptSource = src
  }

  func stop() {
    if let src = acceptSource {
      acceptSource = nil
      listenFd = -1
      src.cancel()
    } else if listenFd >= 0 {
      close(listenFd)
      listenFd = -1
    }
    unlink(socketPath)
  }

  private func acceptClient() {
    let fd = listenFd
    guard fd >= 0 else { return }
    while true {
      let clientFd = accept(fd, nil, nil)
      if clientFd < 0 { break }
      // On macOS/BSD, `accept()` inherits `O_NONBLOCK` from `listenFd`. Clear it so off-main
      // blocking reads honor `SO_RCVTIMEO` instead of failing immediately with `EAGAIN` (`Wave 5d Bug #1`).
      let cflags = fcntl(clientFd, F_GETFL, 0)
      if cflags >= 0 && (cflags & O_NONBLOCK) != 0 {
        _ = fcntl(clientFd, F_SETFL, cflags & ~O_NONBLOCK)
      }
      var noSigPipe: Int32 = 1
      _ = setsockopt(
        clientFd, SOL_SOCKET, SO_NOSIGPIPE, &noSigPipe, socklen_t(MemoryLayout<Int32>.size))
      var timeout = timeval(tv_sec: 5, tv_usec: 0)
      _ = setsockopt(
        clientFd, SOL_SOCKET, SO_RCVTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))
      _ = setsockopt(
        clientFd, SOL_SOCKET, SO_SNDTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))
      handleClientOffMain(clientFd)
    }
  }

  private func handleClientOffMain(_ clientFd: Int32) {
    DispatchQueue.global(qos: .userInitiated).async { [weak self] in
      // Perform blocking socket reads off `.main` and off the accept queue so a slow client never
      // stalls the AppKit run loop or other clients.
      var requestBytes = Data()
      var buf = [UInt8](repeating: 0, count: 8_192)
      while requestBytes.count < 65_536 {
        let n = read(clientFd, &buf, min(buf.count, 65_536 - requestBytes.count))
        if n > 0 {
          requestBytes.append(contentsOf: buf[0..<n])
          if buf[0..<n].contains(0x0A) { break }
        } else if n < 0 && errno == EINTR {
          continue
        } else {
          break
        }
      }
      // Frame NDJSON at the first newline so pipelined clients parse cleanly.
      let lineBytes: Data
      if let nl = requestBytes.firstIndex(of: 0x0A) {
        lineBytes = requestBytes.prefix(upTo: nl)
      } else {
        lineBytes = requestBytes
      }
      let parsed =
        (!lineBytes.isEmpty)
        ? (try? JSONSerialization.jsonObject(with: lineBytes) as? [String: Any])
        : nil
      DispatchQueue.main.async { [weak self] in
        let reply: [String: Any]
        if let self, let json = parsed {
          reply = self.handleCommand(json)
        } else if self == nil {
          reply = ["ok": false, "error": "host closed"]
        } else {
          reply = ["ok": false, "error": "invalid request"]
        }
        DispatchQueue.global(qos: .userInitiated).async {
          Self.writeReplyAndClose(clientFd, reply: reply)
        }
      }
    }
  }

  private static func writeReplyAndClose(_ clientFd: Int32, reply: [String: Any]) {
    if var out = try? JSONSerialization.data(withJSONObject: reply, options: [.sortedKeys]) {
      out.append(0x0A)
      out.withUnsafeBytes { ptr in
        guard let base = ptr.baseAddress else { return }
        var written = 0
        while written < ptr.count {
          let n = write(clientFd, base.advanced(by: written), ptr.count - written)
          if n > 0 {
            written += n
          } else if n < 0 && errno == EINTR {
            continue
          } else {
            break
          }
        }
      }
    }
    close(clientFd)
  }

  @MainActor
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
    case "scroll":
      guard let testId = cmd["testId"] as? String,
        let id = host.testIds.first(where: { $0.value == testId })?.key
      else {
        return ["ok": false, "error": "unknown scroll testId"]
      }
      let offset =
        (cmd["offset"] as? NSNumber)?.doubleValue ?? (cmd["y"] as? NSNumber)?.doubleValue ?? 0
      let ok = scriptAppScroll(host, id, offset)
      if ok { _ = scriptAppScrollSettle(host, id) }
      return showPayload(host, ok: ok)
    case "url":
      if let targetUrl = cmd["url"] as? String, !targetUrl.isEmpty, let session = host.session {
        let bytes = Array(targetUrl.utf8)
        let ok = bytes.withUnsafeBufferPointer {
          exact_session_open(session, $0.baseAddress, $0.count)
        }
        if ok { host.take() }
        return showPayload(host, ok: ok)
      }
      let url = host.session.map { queryAppSessionURL($0) } ?? "/"
      return ["ok": true, "url": url]
    case "key":
      let chars = (cmd["key"] as? String) ?? (cmd["chars"] as? String) ?? ""
      let code = UInt16((cmd["keyCode"] as? NSNumber)?.intValue ?? 0)
      guard !chars.isEmpty || code != 0,
        let ev = NSEvent.keyEvent(
          with: .keyDown, location: .zero, modifierFlags: [],
          timestamp: ProcessInfo.processInfo.systemUptime,
          windowNumber: host.window?.windowNumber ?? 0, context: nil, characters: chars,
          charactersIgnoringModifiers: chars, isARepeat: false, keyCode: code)
      else {
        return ["ok": false, "error": "invalid key"]
      }
      let ok = host.dispatchMacKeyEvent(ev)
      return showPayload(host, ok: ok)
    case "submit":
      guard let testId = cmd["testId"] as? String,
        let id = host.testIds.first(where: { $0.value == testId })?.key
      else {
        return ["ok": false, "error": "unknown field testId"]
      }
      deliverAppFieldSubmit(host, id)
      return showPayload(host, ok: true)
    case "contextmenu":
      guard let testId = cmd["testId"] as? String,
        let id = host.testIds.first(where: { $0.value == testId })?.key,
        let v = host.views[id]
      else {
        return ["ok": false, "error": "unknown testId"]
      }
      let pt = v.convert(NSPoint(x: v.bounds.midX, y: v.bounds.midY), to: host)
      let ok = host.triggerContextMenu(for: id, at: pt)
      var res = showPayload(host, ok: ok)
      res["items"] = host.lastContextMenuItems.map(\.title)
      return res
    case "select":
      guard let testId = cmd["testId"] as? String,
        let value = cmd["value"] as? String,
        let id = host.testIds.first(where: { $0.value == testId })?.key,
        let v = host.views[id]
      else {
        return ["ok": false, "error": "unknown select testId"]
      }
      let ok = scriptMacSelectControl(v, value)
      return showPayload(host, ok: ok)
    case "toggle":
      guard let testId = cmd["testId"] as? String,
        let id = host.testIds.first(where: { $0.value == testId })?.key,
        let v = host.views[id]
      else {
        return ["ok": false, "error": "unknown control testId"]
      }
      let ok = scriptMacToggleControl(v)
      return showPayload(host, ok: ok)
    case "range":
      guard let testId = cmd["testId"] as? String,
        let value = (cmd["value"] as? String)
          ?? (cmd["value"] as? NSNumber).map({ String($0.doubleValue) }),
        let id = host.testIds.first(where: { $0.value == testId })?.key,
        let v = host.views[id]
      else {
        return ["ok": false, "error": "unknown range testId"]
      }
      let ok = scriptMacRangeControl(v, value)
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
    let url = host.session.map { queryAppSessionURL($0) } ?? "/"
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
