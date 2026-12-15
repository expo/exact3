import ExactAppModules

// Keep at most one not-yet-presented sample. The producer and display link
// run on MainActor so a terminal flush cannot race a frame callback.
@MainActor
final class ExactLatestSamples<Element: Sendable> {
  private let context: ExactModuleContext
  private let send: (Element) -> Void
  private var frame: ExactTicket?
  private var pending: Element?
  private var finished = false

  init(_ context: ExactModuleContext, send: @escaping (Element) -> Void) {
    self.context = context
    self.send = send
  }

  func offer(_ element: Element) {
    guard !finished else { return }
    pending = .some(element)
    if frame == nil {
      frame = context.frames { [weak self] _ in self?.flush() }
    }
  }

  func flush() {
    frame?.stop()
    frame = nil
    guard let element = pending else { return }
    pending = nil
    send(element)
  }

  func finish(flushing: Bool) {
    finished = true
    if !flushing { pending = nil }
    flush()
  }

  static func observe(_ input: AsyncStream<Element>, _ context: ExactModuleContext)
    -> (AsyncStream<Element>, Task<Void, Never>)
  {
    let channel = AsyncStream<Element>.makeStream(bufferingPolicy: .bufferingNewest(1))
    let latest = ExactLatestSamples(context) { channel.continuation.yield($0) }
    let producer = Task { @MainActor in
      for await element in input {
        if Task.isCancelled { break }
        latest.offer(element)
      }
      latest.finish(flushing: !Task.isCancelled)
      channel.continuation.finish()
    }
    return (channel.stream, producer)
  }
}
