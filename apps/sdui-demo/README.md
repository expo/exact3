# Exact SDUI Showcase (`apps/sdui-demo`)

Cross-platform demo app exercising **LLP 1210.000** (FirstParty `X3RS` + Sandboxed `X3WD`) and
**LLP 1020** (Tier 2b Hardened WebView / iframe sandbox) across **Web**, **iOS**, **Android**, and **TUI**.

## What it demonstrates

1. **Live Feed (`/` and `/section/:section`) — FirstParty `X3RS`:**
   - Binary `application/vnd.exact.x3rs+bin` frames built by Rust `ScreenBuilder`.
   - Persistent **Client Island** (`NoteScratchpad`): local draft input and click counter survive
     server refreshes and section switches.
   - **Server Actions** (`bump_counter`, `refresh_feed`, `toggle_unknown`) dispatched back to the
     server, plus graceful fallback when the server references an unknown component (`FutureChartV9`).
2. **Interactive Widgets (`/widgets`) — Sandboxed `X3WD` (0 JS):**
   - **Mortgage Calculator & 30-Year Amortization Chart:** sliders update acyclic State Cell formulas
     and live SVG / native `VectorScene` charts with 120 Hz scrubbing and zero extra HTTP requests.
   - **SDUI Architecture Quiz:** table-backed multi-step quiz with pure State Cell transitions and
     gesture-gated `<= 4 KiB` `WidgetEvent` emission.
   - **Math & Pipeline Diagram:** server-lowered TeX (`MathBox` AST -> MathML Core / native rules)
     and auto-laid-out SDUI architecture flowchart.
3. **Jailed Sandbox (`/artifacts`) — Tier 2b (`LLP 1020`):**
   - Renders only a lightweight preview card (`0` live WebViews / iframes) until opened.
   - Launches an interactive orbital double-pendulum `<canvas>` on a separate sandbox origin with
     strict zero-egress CSP (`connect-src 'none'`), `<= 4 KiB` verified `WidgetEvent` posting,
     `<= 60%` viewport height clamping, and an in-sandbox exfiltration probe (`fetch` + `localStorage`).

## Run on Web (right now)

```sh
cargo run -p exact-sdui-server --example sdui_demo_server
```

Then open `http://127.0.0.1:8787/` in your browser (pass `--bind 0.0.0.0 --port 8787` to connect
physical iOS/Android devices on your local network).

To build the static web bundle directly:

```sh
exact --static-web build apps/sdui-demo --out dist
```

## Run on iOS Simulator (macOS + Xcode)

`apps/sdui-demo/app.contract` automatically selects the opt-in SDUI Apple bridge via
`apple/tool/src/selection.rs` (`Links.swift` -> `ExactSduiSessionBridge`, `ExactVectors`,
`libexact_sdui_host.a`, and `-framework WebKit`), while `apps/hello` pays 0 bytes.

1. Start the server: `cargo run -p exact-sdui-server --example sdui_demo_server`
2. Build and launch the native iOS app on a booted Simulator:
   ```sh
   apps/sdui-demo/ios/run-ios.sh
   ```

## Run on Android (Android SDK + NDK)

1. Start the server: `cargo run -p exact-sdui-server --example sdui_demo_server`
2. Build `libsdui_android.so` + signed `SduiDemo.apk`, forward port `8787`, and launch:
   ```sh
   apps/sdui-demo/android/run-android.sh
   ```

## Run in Terminal (TUI)

1. Start the server: `cargo run -p exact-sdui-server --example sdui_demo_server`
2. Launch the pure-Rust SDUI terminal client (`exact-sdui-tui`):
   ```sh
   cargo run -p exact-sdui-tui --example sdui_demo_tui
   ```
