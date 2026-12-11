# Recipe: your own REST server

The [REST starter](../patterns/rest/app.contract) (`contract vocab rest`) shows a
shared-list Contract app paired with a local server. Its data source validates read responses before returning
them. When a read fails because of a transport error, an HTTP error or an invalid
response, Exact keeps the prior answer and exposes the failure. The view shows
that answer only when `lib.owner == persona`; otherwise, it shows loading or
retry state. A validated empty list is a successful answer.

The starter's writes return shaped replies for operation refusals, such as a
duplicate title, so `then` can keep the form open and display the reason. Its
mutation helper also converts transport failures to shaped replies. If a source
lets a transport rejection escape instead, the mutation gets no new reply, keeps
its previous value, and does not run `then`; `failure(mutation)` explains the
request failure.

The sample `persona` values are public development identities. A real app should
put a stable, non-secret principal id in the resource call and keep bearer
credentials in the granted store. It should await an app-owned current-session
helper inside the data source before issuing authenticated requests, then verify
that the session authorizes the principal named by the resource. Exact does not
provide that session helper. This starter demonstrates owner gating, not a full
authentication lifecycle; a real authenticated view must also gate retained
answers by the app-owned authorized principal and auth generation.

## Where the server lives

`exact test` and `exact verify` run hostless sessions where requests are answered
deterministically (`exact requests` / `exact answer`, or authored `request` fixtures).
When pairing an app with a local development server:

- **Its entry:** `server.ts`, `server/index.ts` or `server/server.ts`, or the one `app.json` names:
  `"commands": { "server": ["bun", "server/main.ts"] }`. Another program runs as written
  (`["python3", "server.py"]`), told `DB` and `PORT` as Bun's is; its first argument that is a file
  of the app is the entry checked for `DB`. Arguments after the entry are passed through in order.
- **Its address:** the first `http://127.0.0.1:<port>` in `app.ts` as the build has it, a setting's
  value in place of its read (or in a module it imports, as the starter's `API`). To use another port, change it there; the server reads it from the same constant.
  An origin fixed at build (a deployed API's) is a setting: `"env": ["API_BASE_URL"]` in `app.json`,
  `const API = import.meta.env.API_BASE_URL ?? 'http://127.0.0.1:8080'` in `app.ts`, its value from the
  environment, `.env.local` or `.env`, in that order. Keep the local server's address as the default.
  The value is inlined into the module on every host, so a secret does not belong there.
- **Its database:** the path in `DB`, which the entry or a module it imports reads:
  `new Database(process.env.DB ?? 'data.db')`.
  If the server keeps no database, set `"server": { "database": false }` beside
  `commands` to omit `DB` and skip scratch database creation and removal; otherwise
  an entry that does not read `DB` is refused.

In hostless `exact test` runs, each test starts in a fresh session with empty client storage.
When running against an external local server, restart it or isolate its scratch database
between runs.
