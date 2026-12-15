import ExactAppModules

import struct ExactModules.CallContext

#if os(macOS)
  import AppKit
#else
  import UIKit
#endif

final class PasteboardModule: ExactModule {
  func copyLabel(context: CallContext, args: LocalPasteboard_CopyLabelArgs) async throws -> Bool {
    #if os(macOS)
      NSPasteboard.general.clearContents()
      return NSPasteboard.general.setString(args.text, forType: .string)
    #else
      UIPasteboard.general.string = args.text
      return true
    #endif
  }
}
