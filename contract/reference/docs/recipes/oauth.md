# Recipe: sign in with OAuth (Google, Microsoft, Auth0, Okta and more)

`@exact/oauth` (`modules/registry/declarations/oauth.json`, paired with
`@exact/auth-session` and `@exact/sign-in`) handles OAuth sign-in and token
refresh (`signIn`, `refresh`, `TokenBundle`). Declare `@exact/oauth` in
`app.json` with the required `net.fetch` origin grants. Devices need trusted
HTTPS or a tunnel; simulators can use loopback HTTP. See
`modules/registry/declarations/oauth.json` and [sign-in](sign-in.md).

```ts
import { oauth } from '@exact/oauth';
// Literal lines. `net.fetch` and `auth.session` take an origin, no path:
// the issuer's, its token endpoint's when it differs, each API's; the
// sign-in page's. Then your registered callback and the session's key.
export const grants = ['net.fetch https://login.example.com', 'net.fetch https://api.example.com',
  'auth.session https://login.example.com', 'auth.callback com.example.app:/oauth',
  'secret.keep example.session'].join('\n');
// The issuer as the provider names it, path and trailing slash included.
// Discovery finds the endpoints; leave `callback` unset.
const provider = oauth({ issuer: 'https://login.example.com/oauth2/default', clientId: 'abc123',
  scopes: ['openid', 'profile', 'offline_access'], key: 'example.session',
  apis: ['https://api.example.com'] }); // fetch and json send the token only here

export function session() {
  return provider.session();
}
export function signIn() {
  return provider.signIn();
}
export function signOut() {
  return provider.signOut();
}
export async function me(signedIn: boolean) {
  return signedIn
    ? { name: String(((await provider.json('https://api.example.com/me')) as { name?: string }).name ?? '') }
    : { name: '' };
}
```

```text
use OAuthSession, OAuthResult from "@exact/oauth"   // at the top of the file

shape Me
  name: string

component Account
  resource session = session() as shape OAuthSession
  resource me = me(session.signedIn) as shape Me else empty(name="")
  mutation signedIn as shape OAuthResult refreshes session, me
  mutation signedOut as shape OAuthResult refreshes session, me
  derive problem = match signedIn { case some(r) => (r.error != "" ? r.error : session.error), case none => session.error }
  action signIn
    send signedIn = signIn()
  action signOut
    send signedOut = signOut()
  action reload
    refresh me
```

- Show the person's data only while `session.signedIn`. `problem` says why the
  last sign-in failed or the provider ended the session: show it when not `""`.
  `auth_session` (502) keeps the host’s reason; it is not retryable by default.
- `fetch` and `json` throw `OAuthError`. Let it throw: the resource fails and
  keeps what it showed. A failed read is not a sign-in problem; do not show it
  as one.
- `refresh me` reads again; sending a mutation instead asks the API twice.
- Keep `session` a resource the sign-in screen reads: it readies the next
  sign-in, so the press opens the browser at once.
- When the provider ends the session,
  `session.error` says why and the screen leaves the signed-in state; a
  network failure, 429 or 5xx keeps it.
