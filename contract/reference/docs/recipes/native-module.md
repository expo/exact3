# Recipe: native modules and device packages in Swift

Standard device capabilities ship as typed `@exact/*` packages declared under
`modules/registry/declarations/` (13 beta packages: `auth-session`, `background`,
`clipboard`, `device`, `keyboard`, `local-auth`, `local-server`, `media`,
`notifications`, `oauth`, `photos`, `sign-in`, `webview`; LLP 1209.003 D1).
Each native Apple capability slice implements the Swift 6 runtime boundary in
`modules/apple-runtime/` (`CallContext`, `CallbackAuthority`, `ModuleHandleRef`,
`ModuleCallError`), receiving an immutable `CallContext` (`sessionId`, `generation`,
`owner`, `requestId`, `origin`, `userActivation`, `foreground`) instead of ambient
global state (`P12`, `P14`).

A value a launch gives the app (an origin a test sets) is not a native module's: mark it
`{ "name": "API_BASE_URL", "launch": true }` in app.json's `env` and read it in app.ts as
`import.meta.env.API_BASE_URL`, which holds it before the module's first request. A launch
sets it in the process's environment (`SIMCTL_CHILD_API_BASE_URL=…` on a simulator;
`contract vocab env` has the rest). Android and the web read the build's value.

Declare device access in `app.json` and the activating source's `grants`
([permissions](permissions.md)). `device.photos-add purpose.savePhoto` derives
`NSPhotoLibraryAddUsageDescription` from that strings key. Grants derive
entitlements too. Apple `infoPlist` and `entitlements` dictionaries refuse every
key.

```contract
type Thermal = {
  state: string,
}

component App
  resource thermal = thermalState() as shape Thermal else empty()
  action check
    refresh thermal
  view
    column
      if pending(thermal)
        progress aria-label="Reading"
      if failed(thermal)
        text "Couldn't read the thermal state."
      text thermal.state testId="thermal"
      button press=check testId="check"
        text "Check again"
```

```ts
import type { Thermal } from './app.contract.d.ts';

export const grants = '';

// Export one named function per Contract source in `app.ts`
// (or import a typed `@exact/*` package operation directly).
export async function thermalState(): Promise<Thermal> {
  return { state: 'unknown' };
}
```

Every native slice enters through the generated registry (`P9`: an unused package
costs 0 bytes and zero link work). Verify Contract and tests with `exact check` and
`exact test`, and build Apple targets with `exact build ios` or `exact build macos`.


## Copy text on the web

Add `"clipboard.write"` to `grants` in `app.json` and call `copyText(value)`
in an action. If the app already imports `writeText` from `"@exact/clipboard"`,
it can call `writeText(text=value)`. Both use the same adapter. It writes the
text captured at the call after the turn commits, while the page is in the foreground.
