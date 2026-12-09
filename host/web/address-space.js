// The local network on the web (LLP 1133.036 D6): the address space Local
// Network Access gives a destination as its URL writes it and the page
// (https://wicg.github.io/local-network-access/), each space's permission as
// the browser answers it, and the rule a tool's, a wake's or a package
// event's fetch or WebSocket open passes: the JS target's (host/web-js
// admission.js) and the page module's (http-body.js `request`).
import { address, admitsNetwork, isCloudMetadata, isLocalNetwork } from './grant-admission.js';

const RANK = { public: 0, local: 1, loopback: 2 };
/** The origin a request that carries none is checked as: not the app's, so D6's rule applies to it. */
export const UNATTRIBUTED = 'unattributed';
/**
 * The space of `host` as written: `loopback`, `local` or `public`; a name the browser resolves is `public` here. The
 * cloud metadata address, which no grant admits as local, is in the browser's local space all the same.
 */
export const spaceOf = host => isLocalNetwork(host, true) ? (isLocalNetwork(host, false) ? 'local' : 'loopback') : isCloudMetadata(host) ? 'local' : 'public';

// Each space's permission as the browser answers it (D8): `unknown` where it
// answers neither name. `local-network-access` is Chrome's name before 145.
const states = { local: 'unknown', loopback: 'unknown' };
const NAMES = { local: ['local-network', 'local-network-access'], loopback: ['loopback-network', 'local-network-access'] };
async function watch(space) {
  for (const name of NAMES[space]) {
    try {
      const status = await navigator.permissions.query({ name });
      states[space] = status.state;
      status.onchange = () => { states[space] = status.state; };
      return;
    } catch { /* a name this browser does not know */ }
  }
}
if (typeof navigator !== 'undefined' && navigator.permissions?.query) { watch('local'); watch('loopback'); }

/** The page's own space. */
const pageSpace = () => spaceOf(globalThis.location?.hostname ?? '');

/** Under the agent: the substitute's state for `space` (`local` or `loopback`), which stands for the browser's (D19). */
export function setSpaceState(space, state) { if (space in states) states[space] = state; }

/**
 * D6: why a fetch of `url` or a WebSocket open asked by `origin` is refused
 * before it is sent, or null. Only a tool's, a wake's or the device's reach
 * to a space less public than the page's is checked, against that space's
 * permission, or `state` where the runner's substitute answers it.
 */
export function reachRefusal(url, origin, state = null) {
  if (!origin || origin === 'app') return null;
  let host;
  try { host = new URL(url).hostname; } catch { return null; }
  return spaceRefusal(spaceOf(host.includes(':') && !host.startsWith('[') ? `[${host}]` : host), origin, state);
}
/** D6 for a destination in `space`, asked by `origin`. */
function spaceRefusal(space, origin, state) {
  if (!origin || origin === 'app' || RANK[space] <= RANK[pageSpace()]) return null;
  state ??= states[space];
  return state === 'granted' ? null : state === 'denied' ? 'local network access is denied' : 'person-required';
}

/**
 * D6's redirect gate: a tool's, a wake's or the device's fetch that would
 * follow redirects goes out with `redirect: "error"` while the browser
 * has not granted every less public space's permission, so
 * the browser never requests a hop that could prompt.
 */
export function redirectFor(origin, redirect, state = null) {
  if (!origin || origin === 'app' || redirect !== 'follow') return redirect;
  const page = RANK[pageSpace()];
  const held = Object.entries(states).some(([space, answered]) => RANK[space] > page && (state ?? answered) !== 'granted');
  return held ? 'error' : redirect;
}

/** The host of `url` a render resolves before it sends a request there (LLP 1172.000 E18), or null: any non-literal
 * hostname (including `.local` and `localhost`), so its resolved address is admitted and pinned before connect. */
export function resolvable(url) {
  const host = new URL(url).hostname;
  return address(host) ? null : host;
}

/**
 * E18: why a request to `url`, whose host resolved to `addresses`, asked by `origin`, is refused before it is sent, or
 * null. A public grant does not reach a private address: each loopback, local, metadata or unspecified address the name
 * resolves to must itself be admitted by `set` (a local-network grant, a line naming that address, or — for non-metadata
 * addresses in the same private space as the granted name — a grant for `url`), and is reached by a tool, a wake or the
 * device only as D6 admits that address's space. An address is read as a URL writes it, so an IPv4-mapped IPv6 address
 * in its dotted form (`::ffff:127.0.0.1`, as a resolver answers it) is the IPv4 address it carries; an unspecified one
 * (`0.0.0.0/8`, `::`, and `0.0.0.0/8` mapped) reaches this host, as loopback does.
 */
export function resolvedRefusal(set, url, addresses, origin = 'app') {
  const at = new URL(url), hostSpace = spaceOf(at.hostname);
  for (const given of addresses) {
    const written = `http://${given.includes(':') && !given.startsWith('[') ? `[${given}]` : given}/`, host = URL.canParse(written) ? new URL(written).hostname : null;
    const a = host && address(host);
    if (!a) return `${at.hostname} resolves to something that is not an address`;
    const space = (a.length === 4 ? a[0] === 0 : a.every(x => x === 0)) ? 'loopback' : spaceOf(host);
    if (space === 'public') continue;
    const addrUrl = `${at.protocol}//${host}${at.port ? ':' + at.port : ''}/`;
    const samePrivate = !isCloudMetadata(host) && space === hostSpace && admitsNetwork(set, url, 'fetch');
    if (!admitsNetwork(set, addrUrl, 'fetch') && !samePrivate)
      return `${at.hostname} resolves to a ${space} address, which its grant does not reach`;
    const unreached = spaceRefusal(space, origin, null);
    if (unreached) return `${at.hostname} resolves to a ${space} address: ${unreached}`;
  }
  return null;
}

/** Collect a request's stream body into one `Uint8Array`, cancelling its reader at once when `signal` aborts. */
export async function readStreamBytes(body, signal) {
  if (!body) return null;
  signal?.throwIfAborted();
  const reader = body.getReader(), chunks = [];
  let total = 0, stop;
  const aborted = signal ? new Promise((_, ended) => signal.addEventListener('abort', stop = () => {
    reader.cancel(signal.reason).catch(() => {});
    ended(signal.reason);
  }, { once: true })) : null;
  try {
    for (;;) {
      const { done, value } = await (aborted ? Promise.race([reader.read(), aborted]) : reader.read());
      signal?.throwIfAborted();
      if (done) break;
      const chunk = value instanceof Uint8Array ? value
        : ArrayBuffer.isView(value) ? new Uint8Array(value.buffer, value.byteOffset, value.byteLength)
        : value instanceof ArrayBuffer ? new Uint8Array(value)
        : typeof value === 'string' ? new TextEncoder().encode(value)
        : (() => { throw new TypeError('request body chunk must be bytes'); })();
      chunks.push(chunk);
      total += chunk.byteLength;
    }
    const out = new Uint8Array(total);
    for (let at = 0, i = 0; i < chunks.length; i++) { out.set(chunks[i], at); at += chunks[i].byteLength; }
    return out;
  } finally {
    signal?.removeEventListener('abort', stop);
    reader.releaseLock();
  }
}
