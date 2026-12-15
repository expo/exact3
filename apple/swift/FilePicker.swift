import UIKit
import UniformTypeIdentifiers

// The document picker hands us temporary copies. Finish the entire selection
// before exposing any of it to Contract. Never put a provider URL in an event.
struct PickedFiles: Sendable {
  let directory: URL
  let payload: String

  static func copy(_ urls: [URL], under root: URL) throws -> Self {
    guard !urls.isEmpty else { throw CocoaError(.fileReadUnknown) }
    let manager = FileManager.default
    let key = UUID().uuidString
    let directory = root.appendingPathComponent("picked").appendingPathComponent(key)
    try manager.createDirectory(at: directory, withIntermediateDirectories: true)
    do {
      var fields: [String] = []
      for (index, url) in urls.enumerated() {
        let attributes = try url.resourceValues(forKeys: [
          .isRegularFileKey, .isSymbolicLinkKey, .contentTypeKey,
        ])
        guard attributes.isRegularFile == true, attributes.isSymbolicLink != true else {
          throw CocoaError(.fileReadUnsupportedScheme)
        }
        let destination = directory.appendingPathComponent(String(index))
        try manager.copyItem(at: url, to: destination)
        let stored = try destination.resourceValues(forKeys: [.fileSizeKey])
        guard let size = stored.fileSize else { throw CocoaError(.fileReadUnknown) }
        let mime = attributes.contentType?.preferredMIMEType ?? "application/octet-stream"
        fields += ["app:/tmp/picked/\(key)/\(index)", url.lastPathComponent, mime, String(size)]
      }
      return Self(directory: directory, payload: fields.joined(separator: "\0"))
    } catch {
      try? manager.removeItem(at: directory)
      throw error
    }
  }
}

final class SceneFilePicker: UIButton, UIDocumentPickerDelegate {
  private weak var host: SessionView?
  private weak var presented: UIDocumentPickerViewController?
  private var request: NativeTarget?
  private var importID: UUID?
  private var types: [UTType] = []
  private var multiple = false

  func apply(_ host: SessionView, _ id: UInt32) {
    guard let snapshot = host.snapshot, let node = snapshot.node(id) else { return }
    if self.host == nil {
      addTarget(self, action: #selector(choose), for: .touchUpInside)
      setTitleColor(.link, for: .normal)
    }
    if let target = request?.target,
      target.node != id || target.generation != node.generation || self.host !== host
    {
      presented?.dismiss(animated: false)
      presented = nil
      request = nil
      importID = nil
    }
    self.host = host
    let label = snapshot.name(id)
    setTitle(label.isEmpty ? "Choose File" : label, for: .normal)
    accessibilityLabel = currentTitle
    isEnabled = node.flags & SceneFlag.disabled == 0 && !snapshot.inert(id)
    let form: ExactSceneFormControl? = snapshot.row(id, .formcontrol)
    multiple = (form?.flags ?? 0) & 32 != 0
    types = snapshot.text(id).split(separator: ",").compactMap { part in
      let token = part.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
      switch token {
      case "*/*": return .data
      case "image/*": return .image
      case "video/*": return .movie
      case "audio/*": return .audio
      default:
        if token.hasPrefix(".") { return UTType(filenameExtension: String(token.dropFirst())) }
        return UTType(mimeType: token)
      }
    }
    if types.isEmpty { types = [.data] }
  }

  @objc private func choose() {
    guard request == nil, isEnabled, let host, let id = UInt32(exactly: tag),
      host.views[id] === self, let target = host.snapshot?.nativeTarget(id),
      let owner = sequence(first: next, next: { $0?.next }).compactMap({ $0 as? UIViewController })
        .first,
      owner.presentedViewController == nil, owner.view.window != nil
    else { return }
    let picker = UIDocumentPickerViewController(forOpeningContentTypes: types, asCopy: true)
    picker.allowsMultipleSelection = multiple
    picker.delegate = self
    picker.popoverPresentationController?.sourceView = self
    picker.popoverPresentationController?.sourceRect = bounds
    request = target
    presented = picker
    owner.present(picker, animated: true)
  }

  func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
    guard presented === controller else { return }
    presented = nil
    request = nil
  }

  func documentPicker(
    _ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]
  ) {
    guard presented === controller, let target = request else { return }
    presented = nil
    guard !urls.isEmpty, multiple || urls.count == 1 else {
      request = nil
      return
    }
    let token = UUID()
    importID = token
    Task { [weak self] in
      let result = await Task.detached(priority: .userInitiated) {
        try PickedFiles.copy(urls, under: FileManager.default.temporaryDirectory)
      }.result
      defer {
        if self?.importID == token {
          self?.importID = nil
          self?.request = nil
        }
      }
      switch result {
      case .failure(let error):
        guard let self, self.importID == token, self.window != nil else { return }
        self.setTitle(error.localizedDescription, for: .normal)
        UIAccessibility.post(notification: .announcement, argument: error.localizedDescription)
      case .success(let files):
        guard self?.importID == token, self?.deliver(target, files.payload) == true else {
          let directory = files.directory
          Task.detached { try? FileManager.default.removeItem(at: directory) }
          return
        }
      }
    }
  }

  private func deliver(_ target: NativeTarget, _ payload: String) -> Bool {
    let id = target.target.node
    guard let host, host.views[id] === self, isEnabled, window != nil,
      let snapshot = host.snapshot, !snapshot.inert(id),
      snapshot.acceptsTarget(id, generation: target.target.generation)
    else { return false }
    // Queue both events against the same selection before either action can redraw.
    let runs = [SceneNativeEvent.controlinput, .controlchange].filter {
      host.postNativeInput(target, $0, value: payload)
    }.count
    for _ in 0..<runs { host.runPosted(shown: true) }
    return runs > 0
  }
}
