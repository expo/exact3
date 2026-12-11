# Recipe: app.json, assets and modules

`app.json` names the app and its contents; `$schema` lists every key.

```json
{
  "$schema": "./tools/browser/app.schema.json",
  "app": { "id": "com.yourcompany.sample", "name": "sample" },
  "name": "sample",
  "modules": ["waveform-view"],
  "audio_session": "playback",
  "icons": [{ "src": "assets/icon-1024.png", "purpose": "any maskable" }],
  "protocol_handlers": [{ "protocol": "sample", "url": "/p/%s" }]
}
```

- **`assets/` and `deck/`** ship except `.DS_Store` files. Contract paths start at the app
  (no leading slash): `image "assets/logo.png"`, a `sound` and `playSound`, a `font` block's
  `400 = "assets/Inter-Regular.ttf"` (then `font-family="Inter"`).
- **Native modules and views:** standard packages are declared under
  `modules/registry/declarations/` and linked only when declared (`P9`,
  [native module](native-module.md)). `modules` lists the hyphenated tags of
  native views ([native views](native-views.md)): a tag the list lacks is
  `bake-unknown-module`.
- **`audio_session`**: `ambient` (default), `playback`, or `playback-mix` for sound over
  other apps' audio. [Sessions](../reference.md#sounds).
- **`app.id` and `app.name`** are set before the first build (`exact new --name --bundle-id`,
  [porting and release](porting-and-release.md)); `app.ts` takes the id from here.
- **`host.ios.launchImage`** `{ "src": "assets/splash.png", "width": 276 }`: the launch
  screen's PNG, `width` points wide, on `background_color`.
- **`host.ios.icon`** `"art/App.icon"`: an Icon Composer `.icon`; dark icons are `color_scheme_dark.icons`.
- **`protocol_handlers`**: `sample://p/abc` is `/p/sample%3A%2F%2Fp%2Fabc` (whole at `%s`).
  Cold, it opens in its route's tab (declare `p "/p/:d"`); running, `go` pushes it on the
  selected tab, `open` on its route's (`vocab navigate`).
- **Other keys:** `userInterfaceStyle` (`dark`/`light`), `categories` (store, Game Mode),
  `data` (`data-*` words a hatch reads), `forma` (design file),
  `typescript.sources` (outside directories `app.ts` imports), `commands` (app helper
  commands such as a local test server).
- **`strings`**: `{ "base": "en" }` sets the base locale for `strings/<locale>.json`.
- **`env`**: settings inlined at build, so never a secret
  ([a REST server](rest-backend.md)). **`host.web.head`**: [a website](website.md).
- **`host.ios.appClip`** `{}`: an App Clip too (`id` `<app id>.Clip` by default; each
  `applinks:` domain is its `appclips:` one).
- **Apple metadata:** grants derive keys ([permissions](permissions.md)), including
  `device.photos-add purpose.savePhoto` for `NSPhotoLibraryAddUsageDescription`.
  `host.ios` and `host.macos` dictionaries `infoPlist` and `entitlements` refuse
  every key; see [bundle metadata](../reference.md#apple-bundle-metadata).
- **Binary inputs** (`app.json`, assets, native slices, grants, `appId`, canvas surfaces,
  fonts, strings) require rebuilding the target (`exact build ios`, `exact build macos`,
  `exact build android`, or `exact build web`). Other `.contract` and `app.ts` edits
  reload directly under `exact dev` ([driving iOS](ios-driving.md)).
