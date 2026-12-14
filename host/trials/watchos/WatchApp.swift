import CoreText
import SwiftUI

private func measureText(
  _ bytes: UnsafePointer<UInt8>?, _ count: Int, _ size: Float, _ width: Float,
  _ out: UnsafeMutablePointer<ExactSceneMetrics>?
) {
  let text = String(decoding: UnsafeBufferPointer(start: bytes, count: count), as: UTF8.self)
  let font = CTFontCreateUIFontForLanguage(.system, CGFloat(size), nil)!
  let run = NSAttributedString(
    string: text, attributes: [.init(kCTFontAttributeName as String): font])
  let framesetter = CTFramesetterCreateWithAttributedString(run)
  let measured = CTFramesetterSuggestFrameSizeWithConstraints(
    framesetter, CFRange(), nil, CGSize(width: CGFloat(width), height: .greatestFiniteMagnitude),
    nil)
  let height = ceil(measured.height)
  out?.pointee = ExactSceneMetrics(
    width: Float(ceil(measured.width)), height: Float(height),
    baseline: Float(min(height, CTFontGetAscent(font))))
}

@MainActor
private final class WatchModel: ObservableObject {
  @Published private(set) var frame: WatchFrame?
  @Published private(set) var failure: String?
  private let driver = WatchDriver(
    plan: Bundle.main.bundleURL.appendingPathComponent("watch.plan"), measure: measureText)
  private var turn: Task<Void, Never>?

  // Enqueue in callback order even if the actor has yet to open the plan.
  func post(_ event: WatchEvent) {
    turn = Task { [weak self, previous = turn] in
      await previous?.value
      guard let self, failure == nil else { return }
      do {
        if let update = try await driver.send(event) { frame = update }
      } catch {
        failure = String(describing: error)
      }
    }
  }
}

private struct WatchContent: View {
  @StateObject private var model = WatchModel()
  @ScaledMetric(relativeTo: .body) private var bodySize: CGFloat = 17

  var body: some View {
    GeometryReader { geometry in
      let size = WatchSize(
        width: Float(geometry.size.width), height: Float(geometry.size.height),
        font: Float(bodySize))
      ZStack {
        if let failure = model.failure {
          ScrollView { Text(verbatim: failure) }
        } else if let frame = model.frame {
          ScrollView {
            ZStack(alignment: .topLeading) {
              ForEach(frame.items) { item in
                control(item)
                  .font(.system(size: item.font))
                  .accessibilityLabel(Text(verbatim: item.name.isEmpty ? item.title : item.name))
                  .accessibilityHidden(item.hidden)
                  .frame(width: item.frame.width, height: item.frame.height, alignment: .leading)
                  .offset(x: item.frame.minX, y: item.frame.minY)
              }
            }
            .frame(
              width: geometry.size.width, height: frame.items.map(\.frame.maxY).max() ?? 0,
              alignment: .topLeading)
          }
        } else {
          ProgressView()
        }
      }
      .onChange(of: size, initial: true) { _, next in
        if next.width > 0 && next.height > 0 { model.post(.size(next)) }
      }
      .onChange(of: model.frame?.ack.revision) {
        if let frame = model.frame { model.post(.shown(frame.ack)) }
      }
    }
  }

  @ViewBuilder
  private func control(_ item: WatchItem) -> some View {
    if let target = item.target {
      Button {
        model.post(.press(target))
      } label: {
        Text(verbatim: item.title).frame(maxWidth: .infinity)
      }
      .disabled(!item.enabled)
    } else {
      Text(verbatim: item.title)
    }
  }
}

@main
struct WatchApp: App {
  var body: some Scene {
    WindowGroup { WatchContent() }
  }
}
