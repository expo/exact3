import UIKit

extension SessionView {
  @discardableResult
  func applyFieldCommands(_ owner: UnsafeMutableRawPointer, _ ack: ExactSceneAcknowledgement?)
    -> Bool
  {
    guard session == owner else { return false }
    // Responder changes may reenter the host. Finish borrowing Core first.
    var commands: [(UInt32, UInt32)] = []
    let receive: @convention(c) (UnsafeMutableRawPointer?, UInt32, UInt32) -> Void = {
      context, kind, argument in
      context!.assumingMemoryBound(to: [(UInt32, UInt32)].self).pointee.append((kind, argument))
    }
    _ = withUnsafeMutablePointer(to: &commands) { buffer in
      if var ack {
        return acknowledgeFieldCommands(owner, &ack, buffer, receive)
      }
      return takeFieldCommands(owner, buffer, receive)
    }
    var explicit = false
    for (kind, argument) in commands {
      guard session == owner else { return true }
      switch kind {
      case 2:
        explicit = true
        focusEditor(argument)
      case 3:
        explicit = true
        if let window, window.isKeyWindow, !window.isHidden,
          let input = KeyboardHost.firstResponder(in: window),
          KeyboardHost.owns(input, in: self)
        {
          _ = input.endEditing(false)
        }
      default:
        break
      }
    }
    return explicit
  }
}
