# LLP 1020: The webview: embedded web content and jailed artifacts

**Type:** RFC
**Status:** Accepted
**Governs:** `modules/packages/webview/`
**Systems:** `modules/packages/webview/`, `apple/swift/Dialogs.swift`, `android/`, `web/src/sdui/`
**Related:** LLP 1020.001, LLP 1020.002, LLP 1172.008.000, LLP 1172.017, LLP 1185.003, LLP 1210.000

## Summary

`@exact/webview` hosts embedded web content in two explicit capability profiles:

1. **Partitioned browser hosting (`LLP 1172.008.000` §3.1):** First-party embedded web views backed by either session-owned ephemeral storage or `(app_id, partition_id)` persistent partitions gated by `webview.partition.attach` / `webview.partition.admin` and exact app-handle equality.
2. **Tier 2b Jailed Artifact container (`LLP 1210.000` D7):** Network-jailed, out-of-process execution for untrusted imperative artifacts (canvas simulations, interactive sandboxes) that exceed `X3WD` declarative bounds.

## 1. Mobile Presentation (Zero Live WebViews in Recycled Chat Rows)

- Inline chat list rows render only a lightweight native preview card (title, aspect box, optional static raster or `VectorScene` preview) so virtualized list scrolling creates **zero** `WKWebView` / Android `WebView` instances and recycles in $O(1)$.
- Tapping the preview card opens **one** ephemeral jailed WebView inside a native detent sheet (`.medium()` / `.large()` detents on iOS `UISheetPresentationController` in `apple/swift/Dialogs.swift` and Material `BottomSheetDialog` on Android).
- Dismissing the sheet tears down the ephemeral instance and releases its renderer process.

## 2. Mandatory Per-Host Security Jail (Tier 2b Artifacts)

All three hosts enforce the same zero-egress sandbox CSP:

```text
default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:image/png data:image/jpeg data:image/webp data:image/gif; font-src data:; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'
```

`data:image/svg+xml` is explicitly omitted from `img-src`.

- **Web (`<iframe>`):** Loaded exclusively from a dedicated separate HTTPS sandbox origin (`https://sandbox.app.example/...`, never `srcdoc`, `blob:`, `about:blank`, or same-origin), with `sandbox="allow-scripts"` only (omitting `allow-same-origin`, `allow-top-navigation*`, `allow-popups`, `allow-forms`, `allow-modals`), `referrerpolicy="no-referrer"`, `allow=""`, and the sandbox-origin HTTP CSP above. Inbound `postMessage` is authenticated strictly by `e.source === iframe.contentWindow` (never `e.origin === "null"`).
- **iOS (`WKWebView`):** `WKWebsiteDataStore.nonPersistent()`, `loadHTMLString(_, baseURL: nil)` (null origin), injected `<meta http-equiv="Content-Security-Policy">` matching the jail above plus a compiled `WKContentRuleList` blocking `.*`, `decidePolicyFor` refusing every URL except `about:blank`, `WKScriptMessageHandler` inside a dedicated `WKContentWorld` checking `frameInfo.isMainFrame`, `javaScriptCanOpenWindowsAutomatically = false`, `allowsLinkPreview = false`, inline/autoplay media disabled, and `webViewWebContentProcessDidTerminate` quarantining to a static fallback card.
- **Android (`WebView`):** `RENDERER_PRIORITY_BOUND`, loaded through `WebViewAssetLoader` on a per-instance synthetic origin (`https://w-<nonce>.exact.invalid/`), `shouldInterceptRequest` returning HTTP `403` for every URL except the exact instance document, `shouldOverrideUrlLoading` returning `true`, file/content/DOM-storage/database/geolocation/multi-window APIs disabled, zero `@JavascriptInterface`, and `WebViewCompat.addWebMessageListener` scoped strictly to the synthetic origin.

## 3. Typed Bridge, Chrome, and Bounds

- Outbound events cross a single typed `WidgetEvent(action, payload)` channel capped at **≤ 4 KiB**, schema-validated, rate-limited, and strictly requiring a host-verified user activation gesture.
- Hosts inject only resolved Forma CSS custom properties (`--forma-*`, refusing `url(...)`, `@import`, and non-token strings) and zero host credentials or tokens.
- Embedded frames clamp height to **≤ 60% of viewport height**, debounce resize messages to suppress unbounded resize loops, and display visible host attribution chrome.
