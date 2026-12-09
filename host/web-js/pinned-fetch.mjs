// A render's outbound request (render.mjs), to the addresses its admission checked its host at (admission.js
// `reachable`, LLP 1172.000 E18): the socket connects to one of those addresses and the name is never looked up again,
// so a name that answers a public address to the check and a private one to the connection (DNS rebinding) reaches
// nothing that was not admitted. The URL's host stays the request's `Host`, and over TLS its server name (SNI) and the
// name its certificate is checked against. A request that carries no addresses (a host written as an address or a
// local name, admitted as written) goes out by the platform's `fetch`.
import http from 'node:http';
import https from 'node:https';
import { Readable, pipeline } from 'node:stream';
import zlib from 'node:zlib';
import { readStreamBytes } from '../web/address-space.js';

/** On a render's request, the addresses its host was admitted at: admission.js sets it, http-cache.mjs carries it to
 * a refetch. A symbol, so no app's init can name it (admission.js copies an init's string keys only). */
export const CONNECT = Symbol.for('exact.connect');

const platformFetch = globalThis.fetch;
const NULL_BODY = new Set([101, 103, 204, 205, 304]);
const REDIRECTS = new Set([301, 302, 303, 307, 308]);
// The codings `fetch` decodes, as it does; null-prototype so a header naming an Object property selects no decoder.
const DECODE = Object.assign(Object.create(null), {
  gzip: zlib.createGunzip, 'x-gzip': zlib.createGunzip, deflate: zlib.createInflate, br: zlib.createBrotliDecompress,
});

/** `response` answering `url`, as each of its clones does. */
function withUrl(response, href) {
  const clone = response.clone;
  return Object.defineProperties(response, {
    url: { value: href, configurable: true },
    clone: { value() { return withUrl(clone.call(this), href); }, configurable: true, writable: true },
  });
}

/** `fetch(input, init)`, connected to `init[CONNECT]` where it names addresses. */
export const renderFetch = (input, init) => (init?.[CONNECT] ? connectFetch(input, init) : platformFetch(input, init));

/** A request to `init[CONNECT]`'s addresses, answered as `fetch` answers it with `redirect` `manual` (a redirect is the
 * response) or `error`. Each request has a connection of its own: one kept for another request might have been
 * admitted under other grants. */
export async function connectFetch(input, init) {
  const addresses = [...init[CONNECT]].map(address => ({ address, family: address.includes(':') ? 6 : 4 }));
  if (!addresses.length) throw new TypeError('a pinned request names no address');
  const request = new Request(input, { ...init, duplex: 'half' }), url = new URL(request.url), { signal } = request;
  if (url.protocol !== 'http:' && url.protocol !== 'https:') throw new TypeError(`a pinned request is HTTP(S), not ${url.protocol}`);
  if (request.redirect === 'follow') throw new TypeError('a pinned request follows no redirect: its caller admits each hop');
  signal.throwIfAborted();
  const bytes = await readStreamBytes(request.body, signal);
  const body = bytes ? Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength) : null;
  signal.throwIfAborted();
  const headers = Object.fromEntries(request.headers);
  headers['accept'] ??= '*/*';
  headers['accept-encoding'] ??= 'gzip, deflate, br';
  if (globalThis.navigator?.userAgent) headers['user-agent'] ??= globalThis.navigator.userAgent;
  if (body) headers['content-length'] = String(body.length);
  // The admitted addresses, whatever name the connection asks for.
  const lookup = (name, options, done) => (options?.all ? done(null, addresses) : done(null, addresses[0].address, addresses[0].family));
  return new Promise((resolve, reject) => {
    const abort = () => { sent.destroy(signal.reason); reject(signal.reason); };
    const sent = (url.protocol === 'https:' ? https : http).request({
      host: url.hostname, port: url.port || undefined, path: url.pathname + url.search, method: request.method, headers, lookup, agent: false,
      ...(url.protocol === 'https:' ? { servername: url.hostname } : {}),
    }, res => {
      try {
        const status = res.statusCode;
        const refused = status < 200 || status > 599 ? `an HTTP status of ${status} is not a response`
          : request.redirect === 'error' && REDIRECTS.has(status) ? 'the response redirected, and the request asked for no redirect' : null;
        if (refused) {
          sent.destroy();
          return reject(new TypeError(refused));
        }
        const out = new Headers();
        for (let i = 0; i < res.rawHeaders.length; i += 2) out.append(res.rawHeaders[i], res.rawHeaders[i + 1]);
        const decode = DECODE[(res.headers['content-encoding'] ?? '').trim().toLowerCase()];
        const empty = NULL_BODY.has(status) || request.method === 'HEAD';
        const stream = empty ? null : decode ? pipeline(res, decode(), () => {}) : res;
        if (empty) res.resume();
        const response = new Response(stream && Readable.toWeb(stream), { status, statusText: res.statusMessage, headers: out });
        resolve(withUrl(response, url.href));
      } catch (error) {
        sent.destroy();
        reject(new TypeError(error?.message ?? String(error), { cause: error }));
      }
    });
    signal.addEventListener('abort', abort, { once: true });
    sent.on('close', () => signal.removeEventListener('abort', abort));
    sent.on('error', error => reject(signal.aborted ? signal.reason : new TypeError(error?.message ?? String(error), { cause: error })));
    sent.end(body ?? undefined);
  });
}
