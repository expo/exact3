import Darwin
import ExactModules
import Foundation

/// Whether a TCP connection to the loopback `port` (IPv6 when `v6`) is accepted.
func connects(port: Int, v6: Bool) -> Bool {
  let fd = socket(v6 ? AF_INET6 : AF_INET, SOCK_STREAM, 0)
  guard fd >= 0 else { return false }
  defer { close(fd) }
  if v6 {
    var addr = sockaddr_in6()
    addr.sin6_len = UInt8(MemoryLayout<sockaddr_in6>.size)
    addr.sin6_family = sa_family_t(AF_INET6)
    addr.sin6_port = in_port_t(UInt16(port)).bigEndian
    addr.sin6_addr = in6addr_loopback
    return withUnsafePointer(to: &addr) {
      $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
        connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in6>.size)) == 0
      }
    }
  }
  var addr = sockaddr_in()
  addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
  addr.sin_family = sa_family_t(AF_INET)
  addr.sin_port = in_port_t(UInt16(port)).bigEndian
  addr.sin_addr = in_addr(s_addr: in_addr_t(0x7f00_0001).bigEndian)
  return withUnsafePointer(to: &addr) {
    $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
      connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) == 0
    }
  }
}

func port(of info: ListenerInfo) -> Int {
  Int(info.address.split(separator: ":").last.map(String.init) ?? "") ?? 0
}

/// The error code a refused call threw, or nil when it was served.
@MainActor
func refusal<T>(_ body: () async throws -> T) async -> String? {
  do {
    _ = try await body()
    return nil
  } catch ModuleCallError.custom(let code, _) {
    return code
  } catch ModuleCallError.invalidArgument(let field, _) {
    return "invalid:\(field)"
  } catch {
    return "\(error)"
  }
}

@main
struct Probe {
  static func main() async {
    let checks = Checks()
    let session = ExactLocalServerSession(sessionId: 1)
    let ctx = context(session: 1)

    let v4 = try? await session.bindLoopback(
      context: ctx, args: ExactLocalServer_BindLoopbackArgs(host: "127.0.0.1", port: 0))
    checks.that(
      v4?.address.hasPrefix("http://127.0.0.1:") == true && port(of: v4!) > 0,
      "an IPv4 loopback bind did not answer its address")
    checks.that(connects(port: port(of: v4!), v6: false), "the IPv4 listener refused a connection")

    let v6 = try? await session.bindLoopback(
      context: ctx, args: ExactLocalServer_BindLoopbackArgs(host: "::1", port: 0))
    checks.that(
      v6?.address.hasPrefix("http://[::1]:") == true && port(of: v6!) > 0,
      "an IPv6 loopback bind did not answer its address")
    checks.that(connects(port: port(of: v6!), v6: true), "the IPv6 listener refused a connection")

    for host in ["0.0.0.0", "203.0.113.10", "example.com", "::"] {
      let code = await refusal {
        try await session.bindLoopback(
          context: ctx, args: ExactLocalServer_BindLoopbackArgs(host: host, port: 0))
      }
      checks.that(code == "NON_LOOPBACK_REFUSED", "a non-loopback host was accepted: \(host)")
    }
    let range = await refusal {
      try await session.bindLoopback(
        context: ctx, args: ExactLocalServer_BindLoopbackArgs(host: "127.0.0.1", port: 70_000))
    }
    checks.that(range == "invalid:port", "an out-of-range port was not refused by validation")

    let foreign = await refusal {
      try await session.bindLoopback(
        context: context(session: 2), args: ExactLocalServer_BindLoopbackArgs(host: "::1", port: 0))
    }
    checks.that(foreign == "FOREIGN_SESSION", "a call for another session was served")

    // A second session's ids are its own: it cannot close the first session's listener.
    let other = ExactLocalServerSession(sessionId: 2)
    let crossed = try? await other.closeListener(
      context: context(session: 2),
      args: ExactLocalServer_CloseListenerArgs(listenerId: v4!.listenerId))
    checks.that(
      crossed == false && connects(port: port(of: v4!), v6: false),
      "another session closed this session's listener")
    await other.destroy(sessionId: 2)

    let closed = try? await session.closeListener(
      context: ctx, args: ExactLocalServer_CloseListenerArgs(listenerId: v4!.listenerId))
    checks.that(closed == true, "closing a bound listener did not answer true")
    checks.that(!connects(port: port(of: v4!), v6: false), "a closed listener still accepted")
    let again = try? await session.closeListener(
      context: ctx, args: ExactLocalServer_CloseListenerArgs(listenerId: v4!.listenerId))
    checks.that(again == false, "closing a closed listener did not answer false")

    await session.destroy(sessionId: 99)
    checks.that(
      connects(port: port(of: v6!), v6: true),
      "a destroy naming another session freed this session's listeners")

    await session.destroy(sessionId: 1)
    checks.that(
      !connects(port: port(of: v6!), v6: true), "a destroyed session still accepted connections")
    let after = await refusal {
      try await session.bindLoopback(
        context: ctx, args: ExactLocalServer_BindLoopbackArgs(host: "127.0.0.1", port: 0))
    }
    checks.that(after == "SESSION_DESTROYED", "a bind after destroy was not refused")
    await session.destroy(sessionId: 1)
    let closeAfter = await refusal {
      try await session.closeListener(
        context: ctx, args: ExactLocalServer_CloseListenerArgs(listenerId: v6!.listenerId))
    }
    checks.that(closeAfter == "SESSION_DESTROYED", "a close after a second destroy was not refused")
    checks.finish()
  }
}
