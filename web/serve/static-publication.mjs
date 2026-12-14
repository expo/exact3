import {createHash} from 'node:crypto';
import {lstatSync, readFileSync, realpathSync} from 'node:fs';
import {readFile, realpath} from 'node:fs/promises';
import {isAbsolute, normalize, resolve, sep} from 'node:path';
import {sha256, webRequestURL} from '../../tools/browser/origin.mjs';
import {canonical, dec, enc} from './route-pattern.js';

const HTML = /\.html?$/i;
const POLICY = /^script-src 'self'( 'sha256-[A-Za-z0-9+/]{43}=')+( blob:)?( 'wasm-unsafe-eval')?; worker-src 'none'; object-src 'none'; base-uri 'none'; frame-ancestors 'self'(?![\s\S])/;

const RAW_TEXT = new Set(['script', 'style', 'textarea', 'title', 'noscript', 'iframe', 'xmp', 'noembed']);
const segments = path => path.slice(1).split('/');
function decode(part) {
  try {
    return decodeURIComponent(part);
  } catch {
    return null;
  }
}
const decodedPath = path => segments(path).map(decode);
const pathKey = parts => parts.includes(null) ? null : JSON.stringify(parts);

// A query as the codec reads it: each pair is name=value, each name appears once, and
// names order by their UTF-8 bytes. Null when the codec would refuse the query.
function queryKey(query) {
  if (/[^\x21-\x7e]/.test(query)) return null;
  const values = new Map();
  for (const pair of query ? query.split('&') : []) {
    const at = pair.indexOf('=');
    const name = at < 0 ? null : decode(pair.slice(0, at)), value = at < 0 ? null : decode(pair.slice(at + 1));
    if (name === null || value === null || values.has(name)) return null;
    values.set(name, value);
  }
  return JSON.stringify([...values].sort(([a], [b]) => Buffer.compare(Buffer.from(a), Buffer.from(b))));
}

// Read the script bodies from emitted HTML, skipping comments, quoted
// attributes and raw-text bodies that may themselves contain markup.
function* inlineScripts(html) {
  const tags = /<!--[\s\S]*?-->|<(\/?)([a-z][^\s/>]*)((?:[^>"']|"[^"]*"|'[^']*')*)>/gi;
  for (let tag; (tag = tags.exec(html));) {
    const name = tag[2]?.toLowerCase();
    if (tag[1] || !RAW_TEXT.has(name)) continue;
    const end = new RegExp('</' + name + '(?=[\\s/>])[^>]*>', 'gi');
    end.lastIndex = tags.lastIndex;
    const close = end.exec(html);
    if (!close) throw Error('Unclosed ' + name + ' in publication HTML');
    const body = html.slice(tags.lastIndex, close.index);
    tags.lastIndex = end.lastIndex;
    if (name !== 'script') continue;
    const attributes = new Map(Array.from(tag[3].matchAll(/([^\s=/>]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?/g),
      ([, key, double, single, bare]) => [key.toLowerCase(), double ?? single ?? bare ?? '']));
    const type = attributes.get('type')?.trim().toLowerCase();
    const regionBoot = attributes.has('data-exact-region-boot');
    if (regionBoot || !attributes.has('src') && type !== 'application/json') {
      yield {body, type, regionBoot};
    }
  }
}

function recordedOutput(dist, out) {
  if (typeof out !== 'string' || !out.length) return false;
  if (isAbsolute(out)) return resolve(out) === dist;
  const suffix = normalize(out).split(sep).filter(part => part && part !== '.' && part !== '..');
  return suffix.length > 0 && dist.endsWith(sep + suffix.join(sep));
}

// A route parameter uses the route codec's forgiving percent decoding. Raw
// traversal, backslashes and NUL keep the same refusal as file requests.
function routePath(target) {
  if (!target?.startsWith('/') || target.startsWith('//')) return null;
  const path = target.split(/[?#]/, 1)[0];
  const decoded = dec(path, false);
  if (/[\\\0]/.test(decoded) || /(?:^|\/)\.{1,2}(?:\/|$)/.test(decoded)) return null;
  return canonical(path);
}

// The pattern row a path selects, as the loaders select it: the first in declared order
// whose literal segments equal the path's and whose parameters are not empty.
function selectRow(shapes, parts) {
  return shapes.find(([pattern]) => pattern.length === parts.length
    && pattern.every((part, i) => part === null ? parts[i] !== '' : part === parts[i]))?.[1];
}

// Whether a route table row addresses the given route pattern. The notfound row, and a
// concrete URL that selects no pattern row, address the notfound route's empty pattern,
// unless the concrete URL matches the route's own pattern (e.g. prerendered `pages=` routes).
function patternShape(pattern) {
  return decodedPath(canonical(pattern)).map(part => (part?.startsWith(':') ? null : part));
}

function matchesPattern(url, pattern) {
  if (!pattern) return false;
  const parts = decodedPath(canonical(url).split('?', 1)[0]);
  const shape = patternShape(pattern);
  return shape.length === parts.length
    && shape.every((part, i) => (part === null ? parts[i] !== '' && parts[i] !== null : part === parts[i]));
}

function servesPattern(row, pattern, shapes) {
  if (row.notfound) return true;
  if (typeof row.pattern === 'string') return canonical(row.pattern) === canonical(pattern);
  const selected = selectRow(shapes, decodedPath(canonical(row.url).split('?', 1)[0]));
  if (selected) return canonical(selected.pattern) === canonical(pattern);
  return pattern === '' || matchesPattern(row.url, pattern);
}

// The route-to-template manifest a continuation opens later routes by: its first statement,
// a JSON object or, in a literal publication, a map of JSON pairs. Read at that one place.
function continuationPaths(source) {
  const prefix = 'const regionPaths=', map = 'new Map(';
  if (!source.startsWith(prefix)) throw Error('The region continuation must begin with its template manifest');
  const literal = source.startsWith(map, prefix.length), start = prefix.length + (literal ? map.length : 0);
  let depth = 0, end = -1;
  for (let i = start, string = false; i < source.length && end < 0; i++) {
    const c = source[i];
    if (string) {
      if (c === '\\') i++;
      else if (c === '"') string = false;
    } else if (c === '"') string = true;
    else if (c === '{' || c === '[') depth++;
    else if ((c === '}' || c === ']') && --depth === 0) end = i + 1;
  }
  const close = literal ? ');' : ';';
  if (end < 0 || !source.startsWith(close, end)) throw Error('The region continuation has a malformed template manifest');
  const value = JSON.parse(source.slice(start, end));
  const entries = literal ? value : Object.entries(value);
  if (!Array.isArray(entries) || entries.some(pair => !Array.isArray(pair) || pair.length !== 2
      || pair.some(text => typeof text !== 'string'))) {
    throw Error('The region continuation has a malformed template manifest');
  }
  return new Map(entries);
}

// The region module a script declares in its first statement, `const <name>=` and a JSON
// string, or undefined when it begins otherwise. Read at that one place.
function declaredModule(source, name) {
  const prefix = 'const ' + name + '=', end = source.indexOf(';', prefix.length);
  if (!source.startsWith(prefix)) return undefined;
  let path;
  try {
    path = end > 0 && JSON.parse(source.slice(prefix.length, end));
  } catch {}
  return typeof path === 'string' ? '/' + path : null;
}

// The continuation a shared region module (the press loader, the shared URL module) opens.
function openedContinuation(source, module) {
  const path = declaredModule(source, 'regionContinuation');
  if (!path) throw Error(module + ' must begin with the continuation it opens');
  return path;
}

/** The adjacent build envelope records the served files and the policy of each split document. */
export function staticPublication(dist) {
  const record = dist + '.json';
  let envelope;
  try {
    envelope = JSON.parse(readFileSync(record, 'utf8'));
  } catch (error) {
    if (error instanceof SyntaxError) throw Error('Malformed build envelope ' + record, {cause: error});
    throw error;
  }
  const {exit_code: status, artifacts, result, receipt, verb} = envelope ?? {};
  const out = receipt?.input?.out;
  if (receipt?.tool !== 'exact-static-web' || verb !== 'build' || !recordedOutput(dist, out)) {
    throw Error('The build envelope must describe this static web publication');
  }
  if (status !== 0 || !Array.isArray(artifacts) || !Array.isArray(result?.files)) {
    throw Error('A successful static web build envelope is required');
  }
  const root = realpathSync(dist);
  const names = new Set(result.files.map(({file}) => file));
  if (!names.size) throw Error('The build envelope has an empty inventory');
  if (names.size !== result.files.length) throw Error('The build envelope must record every file once');
  for (const file of names) {
    if (typeof file !== 'string' || /[\\\0]/.test(file) || file.split('/').some(part => !part || part === '.' || part === '..')) {
      throw Error('The build envelope names a file outside the publication');
    }
  }
  const prefix = out.replace(/\/+$/, '') + '/';
  const files = new Map(artifacts.map(({path, revision}) => {
    const file = typeof path === 'string' && path.startsWith(prefix) && path.slice(prefix.length);
    if (!names.has(file) || !/^[0-9a-f]{64}$/.test(revision)) {
      throw Error('The build envelope must name the artifacts of this directory');
    }
    return [file, revision];
  }));
  if (files.size !== names.size || files.size !== artifacts.length) throw Error('The build envelope must record every artifact once');

  const routed = files.has('routes.json');
  if (routed !== !!lstatSync(resolve(root, 'routes.json'), {throwIfNoEntry: false})) {
    throw Error('The publication directory and envelope disagree about routes.json');
  }

  // A publication without a route table records each document's authored status.
  const statuses = new Map(Object.entries(result.statuses ?? {}));
  for (const [file, status] of statuses) {
    if (routed || !files.has(file) || !HTML.test(file) || !Number.isInteger(status) || status < 100 || status > 999) {
      throw Error('Invalid recorded status for ' + file);
    }
  }
  const reader = result.reader_policies;
  if (reader && (result.regions || routed || Object.keys(reader).join() !== 'index.html')) {
    throw Error('Live Markdown requires a standalone publication');
  }
  const policies = new Map(Object.entries(result.regions?.policies ?? reader ?? {}));
  for (const [file, policy] of policies) {
    if (!files.has(file) || !HTML.test(file) || typeof policy !== 'string' || !POLICY.test(policy)
        || policy.includes(" 'wasm-unsafe-eval'") !== !!reader) {
      throw Error('Invalid recorded policy for ' + file);
    }
  }
  const checked = file => {
    const path = resolve(root, file);
    if (realpathSync(path) !== path) throw Error('Invalid publication file ' + file);
    const bytes = readFileSync(path);
    if (sha256(bytes) !== files.get(file)) throw Error('Publication file has changed: ' + file);
    return bytes;
  };
  const inventoried = (file, source) => {
    if (!files.has(file)) throw Error(source + ' is missing from the publication inventory: ' + file);
    return files.get(file);
  };
  const modules = new Map();
  const moduleTarget = (url, source) => {
    if (modules.has(url)) return modules.get(url);
    const name = typeof url === 'string' && /^\/regions\/([A-Za-z0-9_-]{43})\.js$/.exec(url);
    if (!name) {
      throw Error('Invalid publication module target for ' + source);
    }
    const file = url.slice(1);
    const digest = Buffer.from(inventoried(file, source), 'hex').toString('base64url');
    if (name[1] !== digest) throw Error(source + ' names a module with a different digest: ' + url);
    checked(file);
    const integrity = 'sha256-' + digest;
    modules.set(url, integrity);
    return integrity;
  };
  const {continuation, templates = {}, patterns = {}, shared_url: sharedURL, press, entries} = result.regions ?? {};
  const templateURLs = new Set(Object.values(templates));
  if (result.regions) {
    moduleTarget(continuation, 'The region continuation');
    for (const url of templateURLs) moduleTarget(url, 'A region template');
    // Each route's template is the one the content-addressed continuation opens it with.
    const opened = continuationPaths(checked(continuation.slice(1)).toString('utf8'));
    for (const route of new Set([...opened.keys(), ...Object.keys(templates)])) {
      if (!opened.has(route) || templates[route] !== '/' + opened.get(route)) {
        throw Error('The region continuation opens ' + route + ' with another template than the envelope records');
      }
    }
  }

  const table = routed ? JSON.parse(checked('routes.json')) : [];
  const rows = Array.isArray(table) ? table : Object.entries(table).map(([url, document]) => ({url, document}));
  const exact = new Map(), decoded = new Map(), redirects = new Map(), paths = new Map(), shapes = [];
  const servedBy = new Map();
  let missing = {document: '404.html', status: 404};
  for (const row of rows) {
    if (row.document || !row.redirect) inventoried(row.document, 'A route document');
    if (!row.redirect) {
      if (!servedBy.has(row.document)) servedBy.set(row.document, []);
      servedBy.get(row.document).push(row);
    }
    if (row.notfound) missing = {...row, status: row.status ?? 404};
    else if (row.url) {
      const url = canonical(row.url);
      exact.set(url, row);
      const end = url.indexOf('?');
      const key = pathKey(decodedPath(end === -1 ? url : url.slice(0, end)));
      if (key === null) throw Error('A concrete route has an invalid encoded path: ' + url);
      // Only its exact spelling reaches a row whose query the codec would refuse.
      const query = queryKey(end === -1 ? '' : url.slice(end + 1));
      if (!decoded.has(key)) decoded.set(key, new Map());
      if (query !== null) decoded.get(key).set(query, row);
      if (row.head_path) paths.set(key, row);
    } else {
      const path = canonical(row.pattern);
      if (row.redirect && !path.includes('/:')) {
        if (path !== canonical(row.redirect)) redirects.set(path, row);
        continue;
      }
      const parts = segments(path).map(part => part.startsWith(':') ? null : dec(part, false));
      const key = JSON.stringify(parts);
      if (!parts.includes(null) && !paths.has(key)) paths.set(key, row);
      shapes.push([parts, row]);
    }
  }
  if (routed) inventoried(missing.document, 'The notfound document');
  for (const file of Object.keys(entries ?? {})) {
    if (!policies.has(file)) throw Error('Missing recorded policy for ' + file);
  }

  for (const file of names) {
    if (!HTML.test(file)) continue;
    const scripts = [...inlineScripts(checked(file).toString('utf8'))];
    const policy = policies.get(file);
    const maps = scripts.filter(({type}) => type === 'importmap');
    const sharedBoot = scripts.some(({regionBoot}) => regionBoot);
    if (!policy && (sharedBoot || maps.length)) {
      throw Error('Missing recorded policy for ' + file);
    }
    if (policy) {
      const hashes = new Set(policy.match(/'sha256-[^']+'/g));
      const expected = new Set(scripts.map(({body}) => "'sha256-" + createHash('sha256').update(body).digest('base64') + "'"));
      if (hashes.size !== expected.size || [...expected].some(hash => !hashes.has(hash))) {
        throw Error('Invalid recorded policy for ' + file + ': its inline script hashes differ');
      }
      if (reader) {
        if (maps.length || sharedBoot || policy.includes(' blob:')) throw Error('Invalid standalone reader policy');
        continue;
      }
      const source = 'The import map for ' + file;
      if (maps.length !== 1) throw Error(source + ' must appear once');
      const {imports, integrity, ...other} = JSON.parse(maps[0].body);
      if (Object.keys(other).length || imports?.['regions/'] !== '/regions/'
          || Object.keys(imports).some(name => name !== 'regions/' && name !== 'regions/url')) {
        throw Error(source + ' has unsupported entries');
      }
      if (imports['regions/url'] !== (sharedURL ?? undefined)
          || policy.includes(' blob:') !== !!sharedURL || sharedBoot && !sharedURL) {
        throw Error('Invalid recorded policy for ' + file + ': blob: must match the verified shared URL module');
      }
      const required = new Set([continuation]);
      const entry = entries?.[file];
      if (!templateURLs.has(entry?.template) || typeof entry.press !== 'boolean') {
        throw Error(source + ' has no recorded shell dependencies');
      }
      // A boot opens its press loader through the address its script declares first.
      const loaders = scripts.map(({body}) => declaredModule(body, 'regionPress')).filter(path => path !== undefined);
      if (loaders.length !== +entry.press || loaders.some(path => !path || path !== press)) {
        throw Error('The region boot of ' + file + ' opens another press loader than the envelope records');
      }
      // The loader opens the template of the route that the table serves this document for.
      if (!Object.hasOwn(templates, entry.route) || templates[entry.route] !== entry.template
          || typeof patterns[entry.route] !== 'string') {
        throw Error(source + ' names a template other than its route\'s');
      }
      for (const row of servedBy.get(file) ?? []) {
        if (!servesPattern(row, patterns[entry.route], shapes)) {
          throw Error('The route table serves ' + file + ' for a route other than ' + entry.route);
        }
      }
      if (sharedURL) {
        required.add(sharedURL).add(entry.template);
        if (entry.press) required.add(press);
      } else {
        for (const template of templateURLs) required.add(template);
        if (press) required.add(press);
      }
      for (const url of required) {
        if (!integrity || !Object.hasOwn(integrity, url)) throw Error(source + ' omits integrity for ' + url);
        if (integrity[url] !== moduleTarget(url, source)) {
          throw Error(source + ' has different integrity for ' + url);
        }
      }
      for (const url of Object.keys(integrity)) {
        if (!required.has(url)) throw Error(source + ' names unexpected integrity for ' + url);
      }
    }
  }
  // The shared modules open the continuation they declare, which must be the one recorded here.
  for (const [url, module] of [[press, 'The press loader'], [sharedURL, 'The shared URL module']]) {
    if (url == null) continue;
    moduleTarget(url, module);
    if (openedContinuation(checked(url.slice(1)).toString('utf8'), module) !== continuation) {
      throw Error(module + ' opens another continuation than the envelope records');
    }
  }

  return async target => {
    const raw = routePath(target);
    if (!raw) return {status: 404};
    const redirect = redirects.get(raw);
    const {pathname, search} = new URL(target, 'http://exact.invalid');
    const location = canonical(pathname + search);
    const path = location.split('?', 1)[0], parts = decodedPath(path);
    const key = pathKey(parts);
    const query = queryKey(location.slice(path.length + 1));
    let row = redirect ?? (key === null ? undefined
      : exact.get(location) ?? decoded.get(key)?.get(query) ?? paths.get(key));
    if (!row && webRequestURL(target) && !/%2f/i.test(pathname)) {
      const local = decodeURIComponent(pathname).slice(1);
      const file = routed || files.has(local) ? local : (local && local.replace(/\/$/, '') + '/') + 'index.html';
      if (files.has(file) && (!routed || !HTML.test(file))) row = {document: file, status: statuses.get(file)};
    }
    if (!row && (path === '/' || !path.endsWith('/'))) row = selectRow(shapes, parts);
    row ??= missing;
    const status = row.status ?? 200;
    if (row.redirect) {
      if (redirect) return {status: row.status ?? 308, redirect: canonical(row.redirect) + search};
      if (parts.some(part => part === null || part.includes('/'))) return {status: 404};
      const source = segments(row.pattern);
      const names = new Map(row.param_map?.split(',').map(pair => pair.split('=')));
      const target = segments(row.redirect).map(part => {
        if (!part.startsWith(':')) return part;
        const value = parts[source.indexOf(':' + names.get(part.slice(1)))];
        if (value === undefined) throw Error('Missing redirect mapping for ' + part);
        return enc(value, b => !/[A-Za-z0-9._~-]/.test(String.fromCharCode(b)));
      });
      return {status: row.status ?? 308, redirect: canonical('/' + target.join('/')) + search};
    }
    const {document: file} = row;
    if (!files.has(file)) {
      if (row === missing) return {status: 404};
      throw Error('Missing publication file ' + file);
    }
    const localPath = resolve(root, file);
    if (await realpath(localPath) !== localPath) throw Error('Invalid publication file ' + file);
    const body = await readFile(localPath);
    if (sha256(body) !== files.get(file)) throw Error('Publication file has changed: ' + file);
    return {status, found: {route: '/' + file, body, hash: Buffer.from(files.get(file), 'hex'), policy: policies.get(file)}};
  };
}
