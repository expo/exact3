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

On Android hybrid builds (`android/hybrid/build.sh`), app-owned native views live in
`modules/android/*.kt` and compile in an isolated Kotlin module (`-module-name exact-app-modules`)
so app code uses its own package without colliding with host names or accessing `internal` host
APIs. Import `exact.android.*`, subclass `ExactModule` and `ExactNativeInstance`, register each
hyphenated tag with `ExactNativeFactory.of`, and expose one top-level
`exactModule(context: ExactModuleContext): ExactModule`:

```kotlin
package myapp.views

import android.widget.TextView
import exact.android.ExactModule
import exact.android.ExactModuleContext
import exact.android.ExactNativeEvents
import exact.android.ExactNativeFactory
import exact.android.ExactNativeInstance

class BadgeModule(context: ExactModuleContext) : ExactModule(context) {
    override val views = mapOf(
        "badge-card" to ExactNativeFactory.of<BadgeModule> { mod, props, events ->
            BadgeCardInstance(mod, props, events)
        },
    )
}

class BadgeCardInstance(
    mod: BadgeModule,
    initialProps: Map<String, String>,
    events: ExactNativeEvents,
) : ExactNativeInstance(events) {
    override val view = TextView(mod.androidContext).apply {
        setOnClickListener { events.message(text.toString()) }
    }

    init {
        setProps(initialProps)
        events.load()
    }

    override fun setProps(props: Map<String, String>) {
        view.text = props["label"].orEmpty()
    }
}

fun exactModule(context: ExactModuleContext): ExactModule = BadgeModule(context)
```

- **Measurement:** Apple `measure(maxWidth:maxHeight:)` reads only published snapshot state and never
  blocks on main or acquires a door reservation (`P2`).
- **Commands:** Apple mutations enter `@MainActor apply(command:)` through `ViewCommandEnvelope` with
  `commandSeq`, `viewId`, `incarnation`, `requiredMountRevision`, and `ViewReplayPolicy`.
- **Sessions and driving:** drive screens containing native views via `exact dev ios` (toggle
  logs with `l`) or `exact open ios /` and `exact press ios <test-id>`, and build Android APKs with
  `./android/hybrid/build.sh <app-dir>`.
- **Zero cost when unused (`P9`):** native view link units enter only when declared by the app
  (on Android, without `--cfg exact_native_views` the Rust `EXNV` encoder is omitted and Kotlin
  compiles `ExactNativeViewHostStub` stripped by R8 in release builds; `verify-hybrid
  --no-native-views` refuses any leaked native-view class or `.dynsym` export).
