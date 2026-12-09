# Recipe: data the app ships

Pure-Contract apps declare build-time static `.json`, `.md`, or `.txt` files directly with top-level
`data <name>: <Type> from "./path"` (`LLP 1234`): strictly validated against Contract types at
compile time, zero JavaScript runtime, works on every host and `--static-web` (including 0-JS
`render=build pages=…` prerendering, `LLP 1235`).

```contract
shape City {
  id: string
  name: string
  country: string
}

data cities: City[] from "./cities.json"

component Cities {
  view {
    list(listStyle="none") {
      for c in cities key=c.id {
        row(gap=8, padding="8px 16px") {
          text(c.name, testId=`city-${c.id}`)
          text(c.country, color="-exact-secondary-label")
        }
      }
    }
  }
}
```

`cities.json`, beside `app.contract` (relative path inside the app root, <= 16 MiB; unknown and
duplicate JSON keys are refused at compile time):

```json cities.json
[{ "id": "1", "name": "Lyon", "country": "France" }, { "id": "2", "name": "Osaka", "country": "Japan" }]
```

- Share static data across `.contract` files via `use cities from "./cities.contract"`.
- An edit to the JSON or Markdown file invalidates `SourceGraph` and `inputs_sha256` automatically.
- When an app already has an `app.ts` data module that transforms or indexes JSON dynamically,
  `import cities from './cities.json'` in `app.ts` still works with no grant.
- A file read by path at run time (large, binary, or opened by a native module) is
  app.json's `host.ios.resources` (and `.macos`), read with `fs.read bundle:/Resources/…`
  ([files and grants](files-and-grants.md)). Its `from` is a directory of its own
  (`data-files/`), never one Exact owns: `assets/` `deck/` `gpu/` `fonts/` `strings/`
  `web/` `apple/` `linux/` `src/` `data/` `modules/` `node_modules/` `target/` `dist/`.
