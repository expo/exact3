import ExactClipboardAdapter
import ExactClipboardFFI
import ExactModules

#if canImport(UIKit)
  import UIKit
#else
  import AppKit
#endif

@MainActor private let writerKey = unsafeBitCast(ClipboardWriter.self, to: UnsafeRawPointer.self)

@MainActor
func closeClipboardWriter(_ view: SessionView) {
  objc_setAssociatedObject(view, writerKey, nil, .OBJC_ASSOCIATION_ASSIGN)
}

@MainActor
func drainClipboardWrites(_ view: SessionView) {
  guard let session = view.session, let header = view.snapshot?.header else { return }
  var writes: [String] = []
  withUnsafeMutablePointer(to: &writes) { pointer in
    takeClipboardWrites(session, pointer) { context, bytes, count in
      guard count <= ExactClipboardSession.maxClipboardBytes else { return }
      let text = String(decoding: UnsafeBufferPointer(start: bytes, count: count), as: UTF8.self)
      context?.assumingMemoryBound(to: [String].self).pointee.append(text)
    }
  }
  guard !writes.isEmpty else { return }
  let sessionId = UInt64(header.session)
  let generation = UInt64(header.generation)
  let writer: ClipboardWriter
  if let current = objc_getAssociatedObject(view, writerKey) as? ClipboardWriter,
    current.session == sessionId, current.generation == generation
  {
    writer = current
  } else {
    closeClipboardWriter(view)
    writer = ClipboardWriter(session: sessionId, generation: generation) { [weak view] in
      guard let view, view.session != nil, let header = view.snapshot?.header,
        UInt64(header.session) == sessionId, UInt64(header.generation) == generation
      else { return false }
      #if canImport(UIKit)
        var window = view.window
        #if NAVIGATION
          window = window ?? view.modals.presentedWindow
        #endif
        return window?.windowScene?.activationState == .foregroundActive
      #else
        guard !view.retired, let window = view.window else { return false }
        return NSApp.isActive && window.isVisible && !window.isMiniaturized
      #endif
    }
    objc_setAssociatedObject(view, writerKey, writer, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  }
  for text in writes { writer.input.yield(text) }
}

@MainActor
private final class ClipboardWriter {
  let session: UInt64
  let generation: UInt64
  let input: AsyncStream<String>.Continuation
  private let runner: Task<Void, Never>

  init(session: UInt64, generation: UInt64, isCurrent: @escaping @MainActor @Sendable () -> Bool) {
    self.session = session
    self.generation = generation
    let (stream, input) = AsyncStream<String>.makeStream()
    self.input = input
    runner = Task.detached {
      guard let door = exact_clipboard_writer_open(session, generation, true) else { return }
      defer { exact_clipboard_writer_close(door) }
      let adapter = ExactClipboardSession(sessionId: session, canWriteText: isCurrent)
      for await var text in stream {
        guard !Task.isCancelled else { break }
        let foreground = await isCurrent()
        var request: UInt64 = 0
        let admitted = text.withUTF8 { bytes in
          exact_clipboard_writer_begin(door, bytes.baseAddress, bytes.count, foreground, &request)
        }
        guard admitted else { continue }
        let context = CallContext(
          sessionId: session, generation: generation, owner: session,
          requestId: request, origin: .app, userActivation: false, foreground: foreground)
        do {
          try await adapter.writeText(context: context, args: .init(text: text))
          _ = exact_clipboard_writer_finish(door, request, true)
        } catch {
          _ = exact_clipboard_writer_finish(door, request, false)
        }
      }
      await adapter.destroy(sessionId: session)
    }
  }

  deinit {
    input.finish()
    runner.cancel()
  }
}
