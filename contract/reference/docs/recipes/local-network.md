# Recipe: devices on the local network

A light, a printer or a NAS on the local network is discovered by DNS-SD and
reached with `fetch` where a local-network package is installed. `@exact/local-network`
is not part of the beta package set (`modules/registry/declarations/`); the
Contract and grant structure below shows the pattern for local-network discovery
when that capability slice is available.

1. **Declare** the purpose, each service type, and the reach:

   ```ts
   export const grants = 'device.local-network lanPurpose\nnet.dns-sd _wled._tcp\nnet.fetch local-network';
   ```

   `strings/en.json`: `{ "lanPurpose": "Lights finds and controls the WLED lights on your network." }`,
   the text of Apple's Local Network alert.

2. **Browse** where the list is shown; resolve, in data code, only the instance
   about to be used, and again each time (an address changes):

   ```ts
   const s = await resolveService({ name, type: '_wled._tcp' });
   const r = await fetch(`http://${s.host}:${s.port}/json/si`);
   ```

3. **Explain and recover** in the app's own words:

```text
use browseServices, localNetworkStatus, LocalServices, LocalNetworkStatus from "@exact/local-network"

component App
  resource network = localNetworkStatus() as shape LocalNetworkStatus else empty()
  resource found = browseServices(type="_wled._tcp") as shape LocalServices else empty()
  action openSettings
    openURL("app-settings:")
  view
    column
      if network.available and (network.state == "prompt" or network.state == "unknown")
        text "Lights finds the WLED lights on your network. Your device asks once."
      if network.state == "denied"
        text "Local Network access is off. Turn it on in Settings, or add a light by its address."
        button press=openSettings
          text "Open Settings"
      if not network.available
        text "This device can't look for lights. Add one by its address."
```

- `unknown` is `prompt`: Apple says nothing until a reach.
- **Always offer a typed address**: guest networks drop multicast, and the web,
  Linux and Windows do not browse. It is reached under the same line.
- Know a device by what it states (WLED's `mac`), not its instance name.
- A tool's or a wake's browse only joins one the app runs, and its local
  `fetch` fails `NotAllowedError` (`person-required`) until access is allowed.

**Testing locally:** verify state transitions and permission fallbacks in a
hostless session (`exact test` / `exact open /`, answering released requests
with `exact answer`), or run against a local loopback HTTP fixture during
development (`exact dev macos` or `exact dev ios`).
