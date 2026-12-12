#!/usr/bin/env bun
// Static publication server for `exact --static-web build` (LLP 1172.011, LLP 1241 D1).
// Usage: bun web/serve/serve.mjs --publication <dir> [--port <n>] [--loopback|--lan]
import { createHash } from 'node:crypto';
import { createServer } from 'node:http';
import { readFileSync, realpathSync, statSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { networkInterfaces } from 'node:os';
import { extname, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { acceptsHTML, appDocumentPath, webRequestURL } from '../../tools/browser/origin.mjs';
import { acceptedEncodings, bodyDigest, COMPRESSIBLE, compressionCache, matchesETag } from './compression.mjs';
import { staticPublication } from './static-publication.mjs';

const REGION_TEMPLATE = /^\/regions\/(?:[0-9a-f]{64}|[\w-]{43})\.js$/;
const HASHED_ASSET = /^\/assets\/.+\.([0-9a-f]{12})(?:\.[a-z0-9]+)?$/i;

const CONTENT_TYPES = {
  '.html': 'text/html',
  '.css': 'text/css',
  '.js': 'text/javascript',
  '.mjs': 'text/javascript',
  '.json': 'application/json',
  '.txt': 'text/plain; charset=utf-8',
  '.md': 'text/markdown; charset=utf-8',
  '.xml': 'application/xml',
  '.wasm': 'application/wasm',
  '.plan': 'application/vnd.exact.plan',
  '.png': 'image/png',
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.webp': 'image/webp',
  '.avif': 'image/avif',
  '.gif': 'image/gif',
  '.svg': 'image/svg+xml',
  '.ttf': 'font/ttf',
  '.woff2': 'font/woff2',
  '.ico': 'image/x-icon',
};

export function webContentType(route) {
  if (route === '/manifest.json') return 'application/manifest+json';
  return CONTENT_TYPES[extname(route).toLowerCase()] ?? 'application/octet-stream';
}

export function webCacheControl(found, body = found.body, digest = null) {
  const immutable = 'public, max-age=31536000, immutable';
  if (REGION_TEMPLATE.test(found.route)) {
    const name = found.route.slice('/regions/'.length, -'.js'.length);
    const hash = createHash('sha256').update(body).digest();
    return name === hash.toString(name.length === 64 ? 'hex' : 'base64url') ? immutable : 'no-cache';
  }
  const assetMatch = HASHED_ASSET.exec(found.route);
  if (assetMatch) {
    const actual = typeof digest === 'string' && digest.length >= 8
      ? Buffer.from(digest.slice(0, 8), 'base64url').toString('hex')
      : createHash('sha256').update(body).digest('hex').slice(0, 12);
    return actual === assetMatch[1].toLowerCase() ? immutable : 'no-cache';
  }
  return found.immutable ? immutable : 'no-cache';
}

export function sendStaticBody(req, res, body, headers = {}, status = 200) {
  const bytes = Buffer.isBuffer(body) ? body : Buffer.from(body);
  const size = bytes.length;
  const range = status === 200 && req.method !== 'HEAD' && !req.headers['if-range']
    && /^bytes=(\d*)-(\d*)$/.exec(req.headers.range ?? '');
  const common = { ...headers, 'accept-ranges': 'bytes' };
  if (range && (range[1] || range[2])) {
    const start = range[1] ? Number(range[1]) : Math.max(0, size - Number(range[2]));
    const end = range[1] && range[2] ? Math.min(size - 1, Number(range[2])) : size - 1;
    if (!Number.isSafeInteger(start) || !Number.isSafeInteger(end) || start >= size || end < start) {
      res.writeHead(416, { ...common, 'content-range': `bytes */${size}`, 'content-length': 0 });
      res.end();
      return;
    }
    res.writeHead(206, { ...common, 'content-range': `bytes ${start}-${end}/${size}`, 'content-length': end - start + 1 });
    res.end(bytes.subarray(start, end + 1));
    return;
  }
  res.writeHead(status, { ...common, 'content-length': size });
  res.end(req.method === 'HEAD' ? undefined : bytes);
}

function requestTarget(raw) {
  if (typeof raw !== 'string' || !raw.startsWith('//')) return webRequestURL(raw);
  return webRequestURL(raw.replace(/^\/+/, '/')) && new URL(`http://exact.invalid${raw}`);
}

async function readDirectoryFile(dist, pathname, accept = '') {
  let root;
  try {
    root = realpathSync(dist);
  } catch {
    return { found: null, index: false };
  }
  const prefix = root.endsWith(sep) ? root : root + sep;
  const tryFile = async (route) => {
    let decoded;
    try {
      decoded = decodeURIComponent(route);
    } catch {
      return null;
    }
    if (!decoded.startsWith('/') || decoded.includes('\\') || decoded.includes('\0')) return null;
    const parts = decoded.slice(1).split('/');
    if (parts.some((p) => p === '.' || p === '..' || p.startsWith('.'))) return null;
    if (route.startsWith('/regions/') && !REGION_TEMPLATE.test(route)) return null;
    const at = resolve(root, '.' + decoded);
    try {
      const real = realpathSync(at);
      if (real !== at || !real.startsWith(prefix) || !statSync(real).isFile()) return null;
      return { path: real, route, body: await readFile(real), immutable: false };
    } catch {
      return null;
    }
  };
  let route = pathname === '/' ? '/index.html' : pathname;
  let found = await tryFile(route);
  if (!found && route.endsWith('/')) found = await tryFile(`${route}index.html`);
  if (!found && !extname(route)) found = await tryFile(`${route}/index.html`);
  if (!found && acceptsHTML(accept) && appDocumentPath(pathname, true)) {
    route = '/index.html';
    found = await tryFile('/index.html');
  }
  const index = route === '/' || route === '/index.html' || found?.route === '/index.html';
  return { found, index };
}

export async function serveStatic(dist, req, res, _listener = null, compression = null, publication = null) {
  if (req.method !== 'GET' && req.method !== 'HEAD') {
    res.writeHead(405, { 'cache-control': 'no-store' });
    res.end();
    return;
  }
  let found, index = false, status = 200;
  try {
    if (publication) {
      const document = await publication(req.url);
      if (document.redirect) {
        res.writeHead(document.status, { location: document.redirect });
        res.end();
        return;
      }
      ({ found, status } = document);
    }
  } catch (error) {
    console.error(`serve: ${error.message}; rebuild the publication with --json > ${dist}.json`);
    res.writeHead(500, { 'cache-control': 'no-store' }).end();
    return;
  }
  if (!publication) {
    const target = requestTarget(req.url);
    if (target) ({ found, index } = await readDirectoryFile(dist, target.pathname, req.headers.accept));
  }
  if (!found) {
    res.writeHead(404, { 'cache-control': 'no-store', ...(index ? { vary: 'Accept' } : {}) });
    res.end();
    return;
  }
  const body = Buffer.isBuffer(found.body) ? found.body : Buffer.from(found.body);
  const type = webContentType(found.route), digest = bodyDigest(body);
  const compressed = compression && COMPRESSIBLE.has(type);
  let encoding = null;
  if (compressed) {
    const accepted = acceptedEncodings(req.headers['accept-encoding']);
    encoding = ['br', 'gzip'].find((name) => accepted.has(name) && compression.get(digest, name)) ?? null;
    void compression.warm(digest, body);
  }
  const vary = [index && 'Accept', compressed && 'Accept-Encoding'].filter(Boolean).join(', ');
  const headers = {
    'content-type': type,
    'cache-control': status === 200 ? webCacheControl(found, body, digest) : 'no-store',
    ...(status === 200 ? { etag: `"${digest}${encoding ? `-${encoding}` : ''}"` } : {}),
    ...(found.policy ? { 'content-security-policy': found.policy } : {}),
    ...(vary ? { vary } : {}),
    ...(encoding ? { 'content-encoding': encoding } : {}),
  };
  if (status === 200 && matchesETag(req.headers['if-none-match'], headers.etag)) {
    const { 'content-type': _, 'content-encoding': __, ...validators } = headers;
    res.writeHead(304, validators);
    res.end();
    return;
  }
  sendStaticBody(req, res, encoding ? compression.get(digest, encoding) : body, headers, status);
}

export async function servePublication(args = process.argv.slice(2)) {
  const argv = [...args];
  const value = (flag) => {
    const at = argv.indexOf(flag);
    if (at < 0) return null;
    if (!argv[at + 1] || argv[at + 1].startsWith('--')) {
      console.error(`serve: ${flag} needs a value`);
      process.exit(2);
    }
    return argv.splice(at, 2)[1];
  };
  const published = value('--publication'), portFlag = value('--port');
  const named = argv.filter(a => a !== '--lan' && a !== '--loopback');
  const unsupported = named.find(a => a.startsWith('--'));
  if (unsupported) {
    console.error(`serve: unexpected option ${unsupported}. Use --publication <dir> for a recorded build`);
    return 2;
  }
  if (named.length !== (published ? 0 : 1)) {
    console.error('serve: pass --publication <dir> or one static directory');
    return 2;
  }
  const dist = resolve(published ?? named[0]);
  let publication = null;
  try {
    if (published) publication = staticPublication(dist);
  } catch (error) {
    console.error(`serve: ${error.message}; rebuild the publication with --json > ${dist}.json`);
    return 2;
  }
  const loopback = !argv.includes('--lan') && (argv.includes('--loopback') || process.env.EXACT_LOOPBACK === '1');
  const portText = portFlag ?? process.env.PORT ?? null;
  const port = portText === null || portText === '' ? 8765 : Number(portText);
  if (!Number.isInteger(port) || port < 0 || port > 65535) {
    console.error(`serve: ${portFlag === null ? 'PORT' : '--port'} ${portText} is not a port`);
    return 2;
  }
  const host = loopback ? '127.0.0.1' : '0.0.0.0';
  const compression = compressionCache();
  const server = createServer((req, res) => serveStatic(dist, req, res, { host, port }, compression, publication));
  server.on('error', (error) => {
    console.error(error.code === 'EADDRINUSE' ? `serve: port ${port} is in use; --port <n> names another` : `serve: ${error.message}`);
    process.exit(1);
  });
  server.listen(port, host, () => {
    const urls = [`http://127.0.0.1:${server.address().port}/`];
    if (!loopback) {
      const priv = (a) => /^(192\.168\.|10\.|172\.(1[6-9]|2\d|3[01])\.)/.test(a);
      urls.push(...Object.values(networkInterfaces()).flat().filter((iface) => iface && !iface['internal'] && iface.family === 'IPv4').map((iface) => iface.address).sort((a, b) => priv(b) - priv(a)).map((addr) => `http://${addr}:${server.address().port}/`));
    }
    console.log(urls.join('\n') + `\n  (serving from ${dist}; ctrl-c to stop)`);
  });
  return 0;
}

export { compressionCache, staticPublication };

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exitCode = await servePublication();
}
