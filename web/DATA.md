# Data on the web

## Data layers and `app.ts`

Author app logic on the `Contract -> .ts -> Rust` ladder:

- **Declared HTTP reads and mutations:** write `source` blocks (`url`, `method`, `body json`, `header`) in Contract and call them from `resource` and `mutation` (`send`).
- **Durable local rows** on hosts with an origin collection port use Contract `collection` and `write`. For static publication, see [Offline data on the web](#offline-data-on-the-web).
- **TypeScript (`app.ts`)** exports one named pure function per declared Contract source. Share helpers with named relative imports such as `import { label } from "./effects/label"`. Static web checks every imported `.ts` file inside the app, up to 256 KiB per file, and publishes the group as browser ES modules. Use declared Contract sources for HTTP mutations and authenticated requests. A keyed resource can call the same export for each item. For example, `resource answers = read(id) for id in ids as shape string` calls `read(id)` and returns answers in the order of `ids`.

With the TypeScript tools installed, `exact check web` and static publication check the selected `app.ts` files against the same generated source declarations as `contract build`. A call such as `greet(name)` cannot use an export requiring both `name` and `suffix`. Supply the second argument or make it optional in the export. Editor checks use the supplied Contract buffers. If the tools are unavailable, `web.ts-check-skipped` reports the missing signature check. The publisher still checks imports, exports and purity.

### Calling an API after web sign-in

For a page at `https://app.example.org` whose API requires a bearer token, expose the API through a backend on `https://app.example.org`. Configure `auth.web.kind` as `cookie-session` and set its `session`, `signIn` and `signOut` paths. The backend holds the token and sets an `HttpOnly`, `Secure`, `SameSite=Lax` session cookie. The browser sends that cookie to the page’s own origin. The backend checks the session and adds the bearer header when it calls the upstream API.

```contract
type Profile = { name: string }

source me() -> Profile:
  url "https://app.example.org/api/me"
```

Call `me()` from a resource gated on `account.state == "signed-in"`. Send writes to the same backend using a declared source and mutation. A `{secret:…}` source header is refused by the web publisher. The current cookie-session publisher supports an interactive page without Contract routes. See the [account manifest](tests/auth-cookie/app.json) and [working Contract reads and writes](tests/auth-cookie/app.contract).

### Porting an Exact 2 data module

Give each Contract source a named export in `app.ts`. For example, a call to `hello(n)` selects `export function hello(n: number)`. Move shared computation into local TypeScript modules. On the web those modules become ESM. The mobile TypeScript toolchain compiles app logic to `.ibc` for ibex3.

A mutation can also request a pure result from a named TypeScript export. For example, `send saved = formatDraft(draft)` calls `export function formatDraft(draft)` after the action commits. The reply must match the mutation’s declared shape. On success the mutation refreshes its resources and runs its `then` action.

Move each authenticated write from the old `answer` dispatcher to a declared HTTP source. The source owns the method, URL, headers and body. The action sends the mutation and its `refreshes` clause names the reads to reload. Express an optimistic local change on the web as a Contract state write and handle the mutation's pending and failure states in the UI.

A keyed read can use a declared HTTP source or a pure TypeScript export. Members retain their identity across reordering. Removing a key releases that member, and a late answer cannot replace a value after the key returns. File access and native operations need their own host capabilities.

A web action can keep `copyText(value)` when `app.json` declares the `clipboard.write` grant. See [Copy text on the web](../contract/reference/docs/recipes/native-module.md#copy-text-on-the-web).

### Offline data on the web

Run `exact check web app.contract --json` in the app directory before porting a collection. The unqualified check accepts both Notes declarations. Host admission depends on where the rows live.

| Target | [Local fixture](../apps/notes/fixtures/local/app.contract) (local rows) | [Notes release](../apps/notes/release/app.contract) (account rows) |
| --- | --- | --- |
| Static web | Refused | Refused |
| Android | Refused | Refused |
| iOS | Qualification build only | Admitted by the account build |
| macOS | Admitted by the native host | Refused |

The [web publication census](src/census_tests.rs) tracks the missing origin collection port. [LLP 1172.026.006](../llp/1172.026.006-the-first-collection-an-app-reaches.spec.md) describes the native port. Until the publisher carries it, a static build stops at the collection declaration.

For a small preference or draft, declare a root slot such as `state draft = "" persist`. Its default storage key includes the plan digest and its JSON save limit is 65,536 UTF-16 code units. To carry it across publications on the same origin, list `"draft": {}` in `web_settings.slots` and keep the namespace, version and slot name stable. Each stable value must fit in 16 KiB of UTF-8 JSON. Both forms support scalars, optional scalars and scalar lists. See [Sharing browser settings across publications](../contract/reference/docs/recipes/persisted-setting.md#sharing-browser-settings-across-publications).

For an offline web editor with thousands of records, store rows in IndexedDB from an app-owned view. Declare the view tag (for example, `"modules": ["diary-editor"]`) in `app.json` and mount `diary-editor` in Contract. Implement the view in `modules/web/index.js` and keep shared calculations in pure TypeScript. The [app-owned view example](src/modules.rs#L561-L601) shows the module exports, Contract props and message handler.

Open a database with a stable app-specific name and create an object store with `keyPath: "id"` during its version upgrade. Read an entry with `get(id)`. Save an insert or edit with `put(record)` in a `readwrite` transaction, keeping the same ID on edits. Report success when the transaction completes, surface open or transaction failures to the editor, and close the database when the view is destroyed. The same browser profile and serving origin can reopen those rows after publication. The view owns schema upgrades. If it syncs edits, store each pending edit with its retry ID and reuse that ID on retry. Local writes work offline once the page has loaded. An offline launch also needs a cached page and assets.

#### Signed-out Notes on the web

**Blocked on web support for one local collection.** The first milestone is to run [the local Notes fixture](../apps/notes/fixtures/local/app.contract) unchanged while signed out. The storage backend is still open. Account storage, multiple collections and aggregate queries are separate work.

In a clean copy of `apps/notes/fixtures/local`, run both commands with a fresh output path.

```sh
exact check web app.contract --json
exact --static-web build . --out ../site
```

Today both commands report `web.input-invalid` at the `notes` declaration and the build writes no site. Use the following checks to track the port.

- [ ] Both commands succeed. Serve the published site in a fresh browser profile.
- [ ] Add two notes with distinct titles. Verify that the newer note appears first and record both IDs.
- [ ] Edit and save the older note. Verify that it moves to the top by `updatedAt desc`, retains its ID and leaves exactly two notes.
- [ ] Reload on the same origin. Verify both IDs, the edited title and the order.
- [ ] Serve a second publication with a changed plan digest on the same origin. Reopen it in the same profile without clearing storage and verify the same two notes and order.

### Reads and saves in a routed form

Use the declarative `outlet` when a screen owns the request. A fixed child of a route can declare a resource with arguments supplied by that route. In [the visits example](tests/routes/visits.contract) two copies of the section own different reads. Back restores the surviving visit's values. A conditional section, a hand-written loop or a child-local state key needs a different owner. Put that read on a stable ancestor and pass its result down.

Keep drafts in the editor. For a save that can outlive Back, pass in an action from the root. The [settings example](tests/routes/settings.contract) has four independent edits, one operation in flight and an explicit reload. It sends the loaded revision with each edit. Reload updates the saved snapshot and leaves drafts alone. A forced refresh covers the whole lifted resource family, so this example opens one editor at a time.

Losing a response leaves the write outcome unknown. Prefer retrying with the same operation key and payload if the endpoint supports idempotency. The example exercises a non-idempotent append instead. Its service scopes operation numbers to a single session and can atomically reject a still unseen request. Only use Resolve with that guarantee. A new tab or a page reload needs a new namespace. A durable outbox requires persistence before dispatch.

### Formatted replies and ordered history

Use plain `text` for live editable content. For a formatted response after publication, a service can send ordered runs of `{ text: string, strong: bool, code: bool }`. A Rust producer can call [`exact_markdown::reply_runs`](../markdown/src/reply.rs) on one complete message. It returns literal text for unsupported formatting and declines messages over 2,048 bytes. Render each run as text. Keep the choice of font and weight in the view. A link in a reply grants no action.

The [history example](tests/routes/replies.contract) fetches a page on demand and keeps eight entries. It validates the echoed feed and cursor, sequence order and run bounds before replacing visible state. More fetches the next page. Snapshot explicitly replaces history after expiry. This requires a history API. It cannot subscribe to a server that only sends events. The [browser tests](tests/routed-input-mutation-browser.test.mjs) supply example service responses for all three screens.

For an editor buffer, `exact check --strict --stdin` checks preview admission against that buffer and saved imports. For a web release, also run `exact --static-web build APP --out NEW_DIRECTORY`. A strict preview check alone cannot establish publishability.


## Follow a declared stream

The [reply viewer](tests/fixtures/live-replies/app.contract) follows a same-origin GET. In [app.json](tests/fixtures/live-replies/app.json), `event_streams.event.on_event` names the root action that runs once per decoded event. Set `idle_ms` to the longest expected gap between bytes. Send a comment heartbeat to keep an otherwise quiet connection open. This standalone web beta needs an unkeyed resource without arguments, a pointer, an Accept override or `keep`. Optional `on_open` and `on_end` callbacks take no arguments. Callbacks cannot refresh resources. To fetch paginated history alongside a stream, declare a separate resource with `pages`.

For the example, send HTTP 200 with Content-Type `text/event-stream`. End each record with a blank line.

```text
data: {"snapshot":true,"text":"Build started"}

data: {"snapshot":false,"text":"**Tests passed**"}

```

A malformed event stops this reader. Earlier commits remain visible. Refresh explicitly to reconnect. Use a new snapshot or a separate history request to recover a gap. The example preserves order within one connection. It offers no replay guarantee. Other targets refuse the stream declaration. Use the static web build to check this entry.

## Preview a selected Markdown document

Turn on `"web_live_markdown": true` in the manifest and use `text event.text markup="markdown"` for a single reply. For a transcript, read a list field directly from a live resource or pass the field to a component as a list prop. The resource can wait for startup with a `when` gate.

```contract
for entry in reply.entries key=entry.id:
  column gap=4:
    text entry.id
    if entry.assistant:
      text entry.text markup="markdown" testId=entry.id
    else:
      text entry.text
```

Use a stable row field as the key. The reader formats only the selected text, so a user message like `**hello**` stays literal. Moving a reply leaves it formatted without parsing it again. Plain text siblings may show literals or row fields. An optional `column` or `row` can use numeric `gap` and `padding`. Keep one Markdown binding per row and avoid filters, nested loops, windowing and handlers. A precomputed row still requires a single unconditional Markdown text with constant properties.

The publisher includes the shared Rust reader only for a changing binding. The bundled server uses the recorded script digests and `'wasm-unsafe-eval'` on this page. On an external host use its recorded `reader_policies` header. If the reader is unavailable the original text stays visible. Links, images and values above 16 KiB or 512 pieces also stay literal. Use typed runs for feeds.
