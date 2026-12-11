# Recipe: native views

A view needing a platform API (such as an embedded web document via `@exact/webview` or
platform media) is declared through a typed package's `views` schema (`modules/registry/declarations/`)
or an app module listed in `app.json`'s `modules` (hyphenated tag names). A screen of custom
drawing or animation is boxes, SVG and keyframes. Contract places a declared native view tag:

```text
component Clip
  state last = ""
  action seeked(at: string)
    last = at
  view
    column
      video-view source="intro.mp4" message=seeked aria-label="Intro" height=180
      text last testId="last"
```

On Apple hosts, native view implementations conform to `ExactNativeView` from the ABI-stable
Swift 6 runtime boundary in `modules/apple-runtime/`, separating snapshot-only synchronous
measurement from `@MainActor` command application (`P2`, `P12`):

```swift
public final class VideoViewHost: ExactNativeView, @unchecked Sendable {
    public func measure(maxWidth: Double, maxHeight: Double) -> MeasuredSize {
        MeasuredSize(width: min(maxWidth, 320), height: min(maxHeight, 180))
    }

    @MainActor
    public func apply(command: ViewCommandEnvelope) throws {
        // Apply sequenced, incarnation-checked view commands on the main actor.
    }
}
```

- **Props and events:** package views accept only their declared props and events (`exact check`
  refuses unknown attributes); app-declared module tags pass string props and standard box
  attributes and events (`press`, `change`, `hover`, `focus`, `blur`, `keydown`, `submit`,
  `load`, `message`).
- **Measurement:** `measure(maxWidth:maxHeight:)` reads only published snapshot state and never
  blocks on main or acquires a door reservation (`P2`).
- **Commands:** mutations enter `@MainActor apply(command:)` through `ViewCommandEnvelope` with
  `commandSeq`, `viewId`, `incarnation`, `requiredMountRevision`, and `ViewReplayPolicy`.
- **Sessions and driving:** drive screens containing native views via `exact dev ios` (toggle
  logs with `l`) or `exact open ios /` and `exact press ios <test-id>`.
- **Zero cost when unused (`P9`):** native view link units enter only through the generated
  registry when declared by the app.
