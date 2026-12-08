import { rt } from './rt-link.js';
import { admitsNetwork, admitsSecret, coversPath, createGrantSet, grantError, grantWords, hasGrant, rawGrantText, scopedGrantSet, unionGrantSets } from '../web/grant-admission.js';
import { faultMessage, takeFault } from '../web/faults.js';
import { redirectFor, reachRefusal, readStreamBytes, resolvable, resolvedRefusal, UNATTRIBUTED } from '../web/address-space.js';
export { socketProtocols, admitsNetwork, admitsSecret, coversPath, createGrantSet, grantError, grantWords, hasGrant, rawGrantText, trimGrant, sameGrantDeclaration, scopedGrantSet, unionGrantSets } from '../web/grant-admission.js';

// Captured while the entry graph loads. App source injection never replaces
// the page global, so separately loaded host modules retain browser authority.
const browserFetch = globalThis.fetch?.bind(globalThis);
// A render's resolver of a fetch's host (render.mjs `resolveHost`), likewise captured: an app's write to the global
// does not reach it.
const resolveAddresses = globalThis.__exactAddresses;
// On a render's request, the addresses its host was admitted at, which it connects to (render.mjs's pinned-fetch.mjs).
const CONNECT = Symbol.for('exact.connect');

export class FetchError extends Error {
  constructor(kind, message) { super(String(message)); this.name = 'FetchError'; this.kind = String(kind); }
}

const refusal = capability => `outside the app's grants (${capability})`;
const assetPath = value => typeof value === 'string' && /^\/assets\/(?:[A-Za-z0-9_-]+\/)*[A-Za-z0-9_-]+\.[A-Za-z0-9]+$/.test(value);
const noHeaders = headers => headers == null || [...new Headers(headers)].length === 0;
/** A data fetch's target, taken as `fetch` is called, before a stream, a mutation or a file read can wait for a
 * different page: a `Request` as given, a host asset by the path the app wrote (`hostAsset`), and anything else as an
 * absolute URL (`fetchURL`), which the grants are then checked against. */
export function fetchTarget(input, init) {
  if (typeof Request === 'function' && input instanceof Request) return input;
  if (hostAsset(input, init ?? {}) && init?.exactStream === undefined && !init?.exactPrefetch && init?.exactBodyFrom === undefined) return input;
  return fetchURL(String(input));
}
/** The URL a relative fetch resolves against: the page's own, never the document's base, which is the build's
 * (`<base href="/">`, or a generation's, generations.mjs `withGenerationBase`). In a browser that is `location.href`;
 * in a render it is the page URL its embedder gave (render.mjs `pageAt`), which a render given only a path lacks. */
const pageURL = () => (globalThis.__exactRender ? globalThis.document?.URL : globalThis.location?.href);
/** `value` as an absolute URL, resolved against the page where there is one (so `https:stats` on an `https:` page is a
 * path there). With no page, a reference is refused with its fix, never sent to a stand-in origin. A refusal names
 * no URL: its query may carry a token. */
function fetchURL(value) {
  const base = pageURL();
  if (base ? URL.canParse(value, base) : URL.canParse(value) && new URL(value, 'https://a.invalid/b/').href === new URL(value).href)
    return new URL(value, base).href;
  if (!base && globalThis.__exactRender && URL.canParse(value, 'https://render.invalid/'))
    throw new FetchError('Refused', 'relative fetch has no page origin: render the page at an absolute HTTP(S) URL, or fetch an absolute URL');
  throw new FetchError('Network', 'Invalid URL');
}
const hostAsset = (input, init) => assetPath(input) && String(init.method ?? 'GET').toUpperCase() === 'GET'
  && init.body == null && noHeaders(init.headers);

// `exactTimeout` (ms): the whole exchange ends by then, as on native, and the
// fetch rejects with a FetchError of kind "Timeout".
function deadlineOf(init) {
  const ms = init.exactTimeout;
  if (ms === undefined) return null;
  if (!Number.isInteger(ms) || ms < 1 || ms > 3600000) throw new TypeError('exactTimeout must be an integer number of milliseconds from 1 to 3600000');
  return { ms, signal: AbortSignal.timeout(ms) };
}

// `exactIndependentHttp.maxResponseBytes`: the largest body the fetch takes,
// checked with Hermes's words (js/src/fetch.js); without it, the ordered
// lane's 64 MiB, as on native. Browsers have no lanes, so only the bound applies.
function ceilingOf(init) {
  const independent = init.exactIndependentHttp;
  if (independent === undefined) return 64 * 1024 * 1024;
  const n = independent?.maxResponseBytes;
  if (!Number.isInteger(n) || n <= 0 || n > 67108864) throw new TypeError('exactIndependentHttp.maxResponseBytes must be an integer from 1 to 67108864');
  return n;
}

// Read a response's clone to its end, refused the moment it passes `limit`
// (LLP 1109 D3: a response over its size limit is `refused` on every host).
// A failed read lets both branches go at once: a branch's cancel settles only
// when the other's does, so awaiting one would wait on a body that never ends.
export async function within(response, limit) {
  const reader = response.clone().body?.getReader();
  if (!reader) return;
  let size = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) return;
      if ((size += value.length) > limit) throw new FetchError('Refused', 'HTTP response exceeds limit');
    }
  } catch (error) { reader.cancel().catch(() => {}); response.body?.cancel().catch(() => {}); throw error; }
}

// `expires`, when a caller already spent part of the deadline (an
// `exactBodyFrom` read, ts-fetch.js): its instant on the page's clock and the
// deadline as the caller gave it, checked just before the request goes out.
/** `fetch`'s `redirect` as the native prelude checks it, read once: the
 * init's, else a `Request`'s, else `follow`; any other word is a `TypeError`. */
export function redirectOf(input, init) {
  const raw = init?.redirect;
  const mode = raw !== undefined ? String(raw) : typeof Request === 'function' && input instanceof Request ? input.redirect : 'follow';
  if (mode !== 'follow' && mode !== 'manual' && mode !== 'error') throw new TypeError('redirect must be follow, manual or error');
  return mode;
}

/** `{...init}` without `skip`, whose getters are not run again. */
export function ownWithout(init, skip) {
  const copy = {};
  for (const key of Object.keys(init)) if (!skip.includes(key)) copy[key] = init[key];
  return copy;
}

/** Where a request takes the deadline of the `AbortSignal.timeout` it carries (ts-fetch.js sets `arm`): called with
 * the signal the request reads and its `exactTimeout`, `arm` answers the function that ends that deadline once the
 * request is done, or nothing when the request has no such deadline. */
export const signalDeadline = { arm: null };

// `read`: how the body is taken before the fetch answers, within the deadline (`exactBodyTo`'s writes it to a file).
// `origin`: who asked it (LLP 1133.036 D6); a tool's, a wake's or the device's reach to a less public space is checked.
// `decided`: `fetchOf` has already armed the signal's deadline before the file work, or found the request has none
// (ts-fetch.js), so it is not weighed again.
export async function fetchWith(set, input, init = {}, expires = null, redirect = redirectOf(input, init), read = within, origin = 'app', decided = false, forced) {
  let value, asset, deadline, signal, own, armed;
  init ??= {};
  deadline = deadlineOf(init);
  let until = expires ?? (deadline ? { at: performance.now() + deadline.ms, ms: deadline.ms } : null);
  const ceiling = ceilingOf(init);
  try {
    asset = hostAsset(input, init);
    value = typeof Request === 'function' && input instanceof Request ? input.url : fetchURL(String(input));
  }
  catch (error) { throw error instanceof FetchError ? error : new FetchError('Network', error?.message ?? error); }
  const invalid = grantError(set);
  if (invalid) throw new FetchError('Refused', invalid);
  if (!asset && !admitsNetwork(set, value, 'fetch')) throw new FetchError('Refused', refusal('net.fetch'));
  // @ref LLP 1103 D1, D2 — a driver fault: the refused connection's failure, never sent.
  if (!asset && takeFault(value)) throw new FetchError('Network', faultMessage(value));
  const unreached = asset ? null : reachRefusal(value, origin);
  if (unreached) throw new FetchError('Refused', `NotAllowedError: ${unreached}`);
  redirect = redirectFor(origin, redirect);
  try {
    const rest = ownWithout(init, ['exactTimeout', 'exactIndependentHttp', 'exactPreload', 'exactPrefetch', 'redirect', 'signal']);
    // A forced ask reloads unless the request stores nothing; Fetch allows only-if-cached same-origin (LLP 1162 D4).
    const cache = init.cache ?? input?.cache, sent = forced && cache !== 'no-store' ? 'reload' : cache;
    const mode = init.mode ?? (sent === 'only-if-cached' && 'same-origin');
    if (sent) rest.cache = sent;
    if (mode) rest.mode = mode;
    // The caller's signal, read once by name, as `fetch` reads its init's members (an inherited one too), else the
    // input `Request`'s (`null` clears the Request's, `undefined` keeps it, as `fetch` has them).
    const given = init.signal;
    if (given !== undefined) rest.signal = given;
    own = given !== undefined ? given : typeof Request === 'function' && input instanceof Request ? input.signal : undefined;
    if (!decided) armed = signalDeadline.arm?.(own, deadline?.ms);
    // The signal's deadline replaces an `exactTimeout` no earlier, as natively (time.js `timers`: `left`)
    if (armed) deadline = until = null;
    // The deadline reaches the request only until its body is read: a
    // response that arrived in time stays readable after the deadline.
    let relay;
    if (deadline) {
      const ended = new AbortController();
      relay = () => ended.abort(deadline.signal.reason);
      deadline.signal.addEventListener('abort', relay, { once: true });
      signal = own ? AbortSignal.any([own, ended.signal]) : ended.signal;
    } else signal = rest.signal;
    // By the clock, just before it goes out: grant work and a body read that
    // held the event loop past the deadline fire no timer first.
    if (until && performance.now() >= until.at) throw new FetchError('Timeout', `the request timed out after ${until.ms} ms`);
    const first = typeof Request === 'function' && input instanceof Request ? input : value, out = { ...rest, ...(signal ? { signal } : {}) };
    // A render admits every request before it is sent, and follows each redirect itself, admitting each hop as a new
    // request (LLP 1172.000 E18): a data fetch by its grants and the reach rule, a host asset by the page's origin, and
    // each by the addresses its host resolves to, which the request then connects to. A browser follows them unseen,
    // and only its last hop is checked, below.
    const ends = signal ?? own;
    const pinned = globalThis.__exactRender ? await reachable(set, value, origin, ends) : null;
    const response = globalThis.__exactRender && redirect === 'follow'
      ? await hops(next => admitHop(set, next, origin, asset, ends), first, value, out, ends, pinned)
      : await browserFetch(first, { ...out, redirect, ...connecting(pinned) });
    // A no-cors response hides its destination; a manual redirect is the browser's opaque-redirect result.
    if (!response.url && response.type !== 'opaqueredirect') {
      response.body?.cancel().catch(() => {});
      throw new FetchError('Refused', "outside the app's grants (net.fetch): response URL is unavailable");
    }
    // A redirect that left the grants names where it led, as
    // the native executor does; the browser followed it to this last hop.
    if (response.url && (asset
      ? new URL(response.url).origin !== globalThis.location?.origin
      : !admitsNetwork(set, response.url, 'fetch'))) throw new FetchError('Refused', `${refusal('net.fetch')}: redirected to ${new URL(response.url).origin}`);
    const landingRefusal = !asset && response.url ? reachRefusal(response.url, origin) : null;
    if (landingRefusal) { response.body?.cancel().catch(() => {}); throw new FetchError('Refused', `NotAllowedError: ${landingRefusal}`); }
    // Its clone is read whole before it answers, as the native executor
    // collects a body: within the deadline, so a stalled body is this fetch's
    // Timeout, and a body the network cuts off is its Network failure
    // (`failure(x)`'s `offline`, LLP 1109 D3); one over its ceiling is
    // Refused, and the response is let go. The response keeps its URL,
    // type and null body, and its own read is served from what the clone took.
    await read(response, ceiling);
    if (deadline) deadline.signal.removeEventListener('abort', relay);
    return response;
  }
  catch (error) {
    if (error instanceof FetchError) throw error;
    if (deadline && signal?.aborted && signal.reason === deadline.signal.reason) throw new FetchError('Timeout', `the request timed out after ${until.ms} ms`);
    // The caller's own abort rejects with its signal's reason, as Fetch and the native prelude do: an
    // `AbortError` for a bare `abort()`, or the very value the app gave it.
    if (own?.aborted) throw own.reason;
    if (error?.name === 'AbortError') throw new FetchError('Aborted', error?.message ?? error);
    throw new FetchError('Network', error?.message ?? error);
  }
  finally { armed?.cancel(); }
}

/** In a render, the addresses a request's host resolves to, by the realm's resolver (render.mjs gives it), looked up
 * once and admitted as the host is, for `origin` (address-space.js `resolvedRefusal`): the request connects to them
 * (`connecting`). Null where the host is written as an address or a local name, admitted as written. A lookup ends
 * the moment `signal` does, with its reason, so an abort or a deadline is never held by a slow resolver nor taken for
 * a failed lookup. */
async function reachable(set, url, origin, signal) {
  const host = resolvable(url), resolve = resolveAddresses;
  if (!host) {
    const why = resolvedRefusal(set, url, [new URL(url).hostname], origin);
    if (why) throw new FetchError('Refused', `NotAllowedError: ${why}`);
    return null;
  }
  if (typeof resolve !== 'function') throw new FetchError('Refused', 'a render resolves a host before it fetches from it, and this realm has no resolver: render with render.mjs');
  signal?.throwIfAborted();
  let addresses, stop;
  try {
    addresses = await (signal ? Promise.race([resolve(host), new Promise((_, ended) => signal.addEventListener('abort', stop = () => ended(signal.reason), { once: true }))]) : resolve(host));
  } catch (error) {
    if (signal?.aborted) throw signal.reason;
    throw new FetchError('Network', `${host} did not resolve`);
  } finally { signal?.removeEventListener('abort', stop); }
  const why = resolvedRefusal(set, url, addresses, origin);
  if (why) throw new FetchError('Refused', `NotAllowedError: ${why}`);
  return addresses;
}
/** A request's init members that connect it to the addresses its host was admitted at. */
const connecting = pinned => (pinned ? { [CONNECT]: pinned } : {});
/** A render's redirect hop to `next`, admitted as a new request before it is sent: a host asset's by the page's
 * origin, a data fetch's by its grants and the reach rule; then each by the addresses its host resolves to, which it
 * answers. */
async function admitHop(set, next, origin, asset, signal) {
  if (asset ? next.origin !== globalThis.location?.origin : !/^https?:$/.test(next.protocol) || !admitsNetwork(set, next.href, 'fetch'))
    throw new FetchError('Refused', `${refusal('net.fetch')}: redirected to ${next.origin}`);
  const unreached = reachRefusal(next.href, origin);
  if (unreached) throw new FetchError('Refused', `NotAllowedError: ${unreached}`);
  return reachable(set, next.href, origin, signal);
}
/** `response` answering `redirected`, as each of its clones does. */
function markRedirected(response) {
  const clone = response.clone;
  return Object.defineProperties(response, {
    redirected: { value: true, configurable: true },
    clone: { value() { return markRedirected(clone.call(this)); }, configurable: true, writable: true },
  });
}

const REDIRECTS = new Set([301, 302, 303, 307, 308]);
/** A render's fetch, each redirect taken as a new request that `admit` checks before it is sent (Fetch §4.4
 * HTTP-redirect fetch), and that connects to the addresses `admit` answers (`pinned` for the first). Each hop sends
 * what the one before it did: a 303, or a 301 or 302 of a POST, goes on as a GET with no body; a 307 or 308 sends the
 * body again, a `Request`'s from a copy taken before the first hop, and only a stream the init gave, which was read
 * once, is refused; credentials stay with their origin, and the caller's signal ends every hop. One that followed a
 * redirect answers `redirected`, and so do its clones. */
async function hops(admit, first, url, init, signal, pinned) {
  const request = typeof Request === 'function' && first instanceof Request ? first : null;
  let method = String(init.method ?? request?.method ?? 'GET').toUpperCase(), headers = new Headers(init.headers ?? request?.headers),
    body = init.body;
  // (a Request's body is read by the first hop: the copy is what a 307 or 308 sends)
  let replay = body === undefined && request?.body ? request.clone() : null;
  const credentials = init.credentials ?? request?.credentials;
  let response, n = 0;
  try {
    response = await browserFetch(first, { ...init, redirect: 'manual', ...connecting(pinned) });
    for (; REDIRECTS.has(response.status) && response.headers.has('location'); n++) {
      response.body?.cancel().catch(() => {});
      if (n === 20) throw new FetchError('Network', 'too many redirects');
      if (!URL.canParse(response.headers.get('location'), url)) throw new FetchError('Network', 'a redirect named no valid URL');
      const next = new URL(response.headers.get('location'), url);
      pinned = await admit(next);
      if (response.status === 303 ? method !== 'HEAD' : response.status <= 302 && method === 'POST') {
        method = 'GET'; body = undefined;
        replay?.body?.cancel().catch(() => {});
        replay = null;
        for (const name of ['content-type', 'content-length', 'content-encoding', 'content-language', 'content-location']) headers.delete(name);
      } else if (replay) {
        body = (await readStreamBytes(replay.body, signal)) ?? new Uint8Array(0);
        replay = null;
      } else if (body != null && typeof body.getReader === 'function') throw new FetchError('Network', 'a redirect cannot send a streamed body again');
      if (next.origin !== new URL(url).origin) { headers.delete('authorization'); headers.delete('cookie'); headers.delete('proxy-authorization'); }
      url = next.href;
      response = await browserFetch(url, { ...init, method, headers, body, redirect: 'manual', ...(credentials ? { credentials } : {}), ...(signal ? { signal } : {}), ...connecting(pinned) });
    }
  } finally { replay?.body?.cancel().catch(() => {}); }
  return n ? markRedirected(response) : response;
}

export function fetchHostAsset(input, init = {}) {
  const url = new URL(input, globalThis.document?.baseURI ?? globalThis.location?.href);
  if (url.origin !== globalThis.location?.origin) return Promise.reject(new Error('host asset left the app origin'));
  return browserFetch(url, { ...init, redirect: 'error' });
}

export function createRequestExecutor(appId, sourceSet, readBody = response => response.arrayBuffer()) {
  let storage = null;
  return async (req, signal, controller) => {
    const admitted = scopedGrantSet(sourceSet, req.scope);
    const why = grantError(admitted);
    if (why) return { failed: 2, message: why };
    if (req.canvas) {
      if (globalThis.__exactRender) return { refused: 'canvas capture' };
      const active = controller?.active ?? (() => true), ready = rt.canvasCommitted(req.canvas.surface, active, { type: req.canvas.type, quality: req.canvas.quality });
      ready.catch(() => {});
      const { captureCanvas, writeCanvas } = await import('./canvas-capture.js');
      let status = 200, value;
      try {
        value = await captureCanvas(req.canvas.surface, req.canvas.path,
          (path, bytes) => writeCanvas(appId, admitted, path, bytes, active), ready, active);
      } catch (e) { status = 400; value = { name: e?.name ?? 'EncodingError', message: String(e?.message ?? e) }; }
      return { status, headers: [['content-type', 'application/json']], body: new TextEncoder().encode(JSON.stringify(value)) };
    }
    if (req.storage != null) {
      if (globalThis.__exactRender) return { refused: 'storage request' };
      storage ??= import(new URL('./storage-request.js', import.meta.url).href).then(m => m.createStorageRequests(appId, sourceSet));
      return { storage: await (await storage).run(req.storage, admitted) };
    }
    try {
      // Its ceiling bounds the read inside `fetchWith` too, so an oversized body that never ends is refused, not awaited.
      // It goes out as the asking commit's origin (LLP 1133.036 D6): one it does not carry is not taken for the app's.
      const init = { method: req.method, headers: req.headers, cache: req.forced && req.cache !== 'no-store' ? 'reload' : req.cache, mode: req.mode, body: ['GET', 'HEAD'].includes(req.method) ? undefined : req.raw,
        signal, ...(req.maxResponseBytes != null ? { exactIndependentHttp: { maxResponseBytes: req.maxResponseBytes } } : {}) };
      const response = await fetchWith(admitted, req.url, init, null, redirectOf(req.url, init), within, req.origin ?? UNATTRIBUTED);
      return { status: response.status, headers: [...response.headers], body: new Uint8Array(await readBody(response, req.maxResponseBytes)) };
    } catch (error) {
      return { failed: error?.kind === 'Refused' ? 2 : 1, message: String(error?.message ?? error) };
    }
  };
}

let appSet = null;
export function setAppGrantSet(...sets) {
  appSet = sets.length === 1 ? createGrantSet(sets[0]) : unionGrantSets(...sets);
  return rawGrantText(appSet);
}
export const appGrantSet = () => appSet;

// While a source's `overlay` runs (overlay.js): it shows writes over an answer and has no effects, so `fetch`,
// storage, the store, `native` and `crypto` refuse by name, as the prelude refuses them (js/src/prelude.js): a call
// that returns a promise rejects, any other throws.
export const overlaying = { on: false, say: null }; // `say`: the journal, set by ts-data.js
export const inOverlay = api => {
  const e = Object.assign(new Error(`${api} is unavailable in an overlay, which runs synchronously and has no effects; do the work in the source's answer or the mutation, and pass the overlay what it needs in the mutation's arguments`), { overlay: true });
  overlaying.say?.(`overlay refused: ${e.message}`);
  return e;
};
const effect = api => { if (overlaying.on) throw inOverlay(api); };
// The `secret.keep` names whose line carries a presence policy (LLP 1133.010 D4), each with whether the person may
// leave it plain (`optional`). The web keeps no locked secret (D15): a name that must be locked is never kept here.
const mustLock = (set, name) => (set?.entries ?? []).some(([, source, grant]) => {
  const words = grantWords(source);
  return grant?.[0] === 'secret-keep' && words[1] === String(name) && words.length > 2 && words[3] !== 'optional';
});
// Each backing store's names with a `keepKey` writing its pair, to the newest call's handle. By store, not facade:
// every answer has a facade of its own over the one store.
const keepingByStore = new WeakMap();
const keeping = store => {
  let names = keepingByStore.get(store);
  if (!names) keepingByStore.set(store, names = new Map());
  return names;
};
const unsupported = name => Object.assign(new Error(`NotSupportedError: ${name} is kept locked, and the web keeps no locked secret`), { name: 'NotSupportedError', code: 'NotSupportedError' });
export function createSecretFacade(store, admitted, keys) {
  const refused = name => {
    const parse = grantError(admitted);
    return `secret ${name} is not granted${parse ? ': ' + parse : ''}`;
  };
  const allowed = name => {
    if (globalThis.__exactRender) throw new Error("a render's store is empty and refuses writes"); // LLP 1048.000 D9
    if (!admitsSecret(admitted, name)) throw new Error(refused(name));
  };
  const seen = {
    read: false,
    get(name) {
      effect('store.get()'); name = String(name);
      if (name.startsWith('exact.kept.')) return null;
      seen.read = true;
      return !globalThis.__exactRender && admitsSecret(admitted, name) && !mustLock(admitted, name) ? store.get(name) ?? null : null;
    },
    async exclusive(name, work) {
      effect('store.exclusive()'); name = String(name); allowed(name);
      if (mustLock(admitted, name)) return Promise.reject(unsupported(name));
      const context = globalThis.__exact_async_context, owner = context?.current();
      return store.exclusive(name, () => {
        const before = context?.swap(owner);
        try { return work(); } finally { context?.swap(before); }
      });
    },
    has(name) { return seen.get(name) !== null; },
    locked(name) { effect('store.locked()'); seen.read = true; return false; },
    unlock(name) { try { return Promise.resolve(seen.get(name)); } catch (e) { return Promise.reject(e); } },
    protect(name) { return overlaying.on ? Promise.reject(inOverlay('store.protect()')) : Promise.reject(unsupported(name)); },
    unprotect() { return overlaying.on ? Promise.reject(inOverlay('store.unprotect()')) : Promise.resolve(); },
    set(name, value) {
      effect('store.set()');
      name = String(name); value = String(value);
      allowed(name);
      if (mustLock(admitted, name)) throw unsupported(name);
      store.set(name, value); keeping(store).delete(name);
    },
    forget(name) {
      effect('store.forget()'); name = String(name); allowed(name);
      store.set(name, null); keeping(store).delete(name);
    },
    // The name holds the new handle only once the key service has the pair, so a refused write leaves the key it
    // held; a later keepKey, set or forget of the name while the pair is written supersedes it.
    async keepKey(name, pair) {
      if (overlaying.on) throw inOverlay('store.keepKey()');
      name = String(name); allowed(name);
      if (mustLock(admitted, name)) throw unsupported(name);
      const handle = 'exact.key:' + crypto.randomUUID(), latest = keeping(store), key = String(name);
      latest.set(key, handle);
      try {
        await keys().then(service => service.put(handle, pair));
      } catch (e) {
        if (latest.get(key) === handle) latest.delete(key);
        throw e;
      }
      if (latest.get(key) !== handle) return;
      latest.delete(key);
      store.set(name, handle);
    },
    key(name) { if (overlaying.on) return Promise.reject(inOverlay('store.key()')); const handle = seen.get(name); return handle == null ? Promise.resolve(null) : keys().then(service => service.get(handle) ?? null); },
  };
  return seen;
}
