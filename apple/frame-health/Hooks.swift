@MainActor func installFrameHealth(_ view: SessionView) {
  if #available(iOS 18, *) { FrameHealth.install(view, identity: view.identity) }
}
@MainActor func disposeFrameHealth(_ view: SessionView) {
  if #available(iOS 18, *) { FrameHealth.attached(view)?.dispose() }
}
@MainActor func beginFrameBatch(_ view: SessionView, _ revision: Revision) -> (() -> Void)? {
  if #available(iOS 18, *) {
    return FrameHealth.attached(view)?.beginBatch(revision.header.revision)
  }
  return nil
}
