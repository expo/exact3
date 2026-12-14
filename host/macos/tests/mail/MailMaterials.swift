@MainActor private struct MailMaterials {
  private weak var button: NSView?
  private weak var bar: NSView?

  private func backdrop(
    _ name: String, _ host: SessionView, _ find: (String) -> UInt32?
  ) -> NSView? {
    guard let id = find(name), let backdrop = host.views[id]?.subviews.first,
      isAppBackdropSubview(backdrop)
    else { return nil }
    return backdrop.subviews.first
  }

  func checkHelp(
    _ host: SessionView, _ find: (String) -> UInt32?, open: Bool, deferred: Bool = false
  ) {
    guard #available(macOS 26.0, *) else { return }
    let box = host.views[find("shortcuts")!]!
    precondition(box.isHidden == !open)
    let effect = backdrop("shortcuts", host, find)
    if deferred {
      precondition(effect == nil, "built help glass before the first rows")
      return
    }
    guard let glass = effect as? NSGlassEffectView else { fatalError("missing help glass") }
    precondition(glass.bounds.size == box.bounds.size)
    precondition(glass.cornerRadius == 18 && glass.style == .regular && glass.tintColor == nil)
  }

  mutating func check(
    _ mode: String, _ cycle: Int, _ host: SessionView, _ find: (String) -> UInt32?
  ) {
    if mode == "search" {
      let sidebar = backdrop("command-bar", host, find) as? NSVisualEffectView
      precondition(sidebar?.material == .sidebar)
      return
    }
    guard #available(macOS 26.0, *) else { return }
    guard let face = backdrop("commands", host, find) as? NSGlassEffectView,
      let panel = backdrop("command-bar", host, find) as? NSGlassEffectView
    else { fatalError("missing command glass") }
    if cycle == 0 {
      button = face
      bar = panel
    } else {
      guard button === face, bar === panel else { fatalError("rebuilt command glass") }
    }
    precondition(face.style == .clear && face.tintColor == NSColor.controlAccentColor)
    precondition(panel.style == .regular && panel.cornerRadius == 14 && panel.tintColor == nil)
    for effect in [face, panel] {
      guard let wrapper = effect.superview, let owner = wrapper.superview else {
        fatalError("unmounted glass")
      }
      precondition(wrapper.frame == owner.bounds && effect.frame == wrapper.bounds)
      precondition(wrapper.hitTest(.zero) == nil)
    }
    #if compiler(>=6.4)
      if #available(macOS 27.0, *) {
        precondition(face.effectIsInteractive && !panel.effectIsInteractive)
      }
    #endif
  }

  func dismissed(_ host: SessionView, _ find: (String) -> UInt32?) {
    precondition(backdrop("commands", host, find) == nil, "a closed command retained its glass")
    precondition(find("command-bar") == nil && find("query") == nil)
    for effect in [button, bar].compactMap({ $0 }) {
      precondition(effect.window == nil && effect.superview?.superview == nil)
    }
    // A later owner can request different geometry, tint and interaction.
    guard #available(macOS 26.0, *), let panel = bar as? NSGlassEffectView else { return }
    panel.superview?.frame = NSRect(x: 0, y: 0, width: 32, height: 16)
    panel.tintColor = .systemRed
    panel.cornerRadius = 2
    #if compiler(>=6.4)
      if #available(macOS 27.0, *) { panel.effectIsInteractive = true }
    #endif
  }
}
