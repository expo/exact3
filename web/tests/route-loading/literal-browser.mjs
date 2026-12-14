import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {mkdirSync, readFileSync, readdirSync, writeFileSync} from 'node:fs';
import {join, resolve} from 'node:path';
import {documentFor} from '../routes-publication.mjs';

const root = resolve(import.meta.dir, '../../..');
const manifest = readFileSync(join(import.meta.dir, 'app.json'));

export async function publicationCLI() {
  const configured = process.env.EXACT_ROUTE_LOADING_CLI;
  if (configured) return resolve(configured);
  const build = Bun.spawn(['cargo', 'build', '-p', 'exact-cli', '--bin', 'exact', '--message-format=json'], {
    cwd: root, env: {...process.env, CARGO_INCREMENTAL: '0'}, stdout: 'pipe', stderr: 'inherit',
  });
  const messages = (await new Response(build.stdout).text()).trim().split('\n').map(line => JSON.parse(line));
  assert.equal(await build.exited, 0);
  const executable = messages.find(message => message.target?.name === 'exact' && message.executable)?.executable;
  assert.ok(executable, 'Cargo built the publication CLI');
  return executable;
}

// A chunk is one default export. `wrapChunk` keeps it as `original` and exports `body`'s
// function of the context in its place; `writeChunk` writes a chunk and reseals each
// import map that names it, as a seeded build would.
export function wrapChunk(text, body) {
  const head = 'export default ';
  assert.ok(text.startsWith(head), 'a chunk is one default export');
  return `const original=${text.slice(head.length)};export default $c=>{const view=original($c);${body}}`;
}
const documents = out => readdirSync(out, {recursive: true}).map(String).filter(name => name.endsWith('.html'));
const chunkDigest = body => 'sha256-' + createHash('sha256').update(body).digest('base64url');
// The document with its map naming `digest` for `path`, or undefined when no map names it.
function reseal(html, path, digest) {
  let named = false;
  const next = html.replace(/<script type="importmap">([^<]*)<\/script>/, (whole, text) => {
    const map = JSON.parse(text);
    if (!map.integrity[path]) return whole;
    map.integrity[path] = digest;
    named = true;
    return `<script type="importmap">${JSON.stringify(map)}</script>`;
  });
  return named ? next : undefined;
}
export function writeChunk(out, path, body) {
  writeFileSync(join(out, path), body);
  let sealed = 0;
  for (const name of documents(out)) {
    const next = reseal(readFileSync(join(out, name), 'utf8'), path, chunkDigest(body));
    if (next !== undefined) writeFileSync(join(out, name), next);
    sealed += next !== undefined;
  }
  assert.ok(sealed > 0, 'a written chunk is named by some import map');
}
// The press loader every press document of a publication opens, by the address its boot
// declares first.
export const pressModules = out => new Set(documents(out).flatMap(name =>
  [...readFileSync(join(out, name), 'utf8').matchAll(/const regionPress="(regions\/[^"]+\.js)";/g)].map(m => '/' + m[1])));
export function pressModule(out) {
  const paths = pressModules(out);
  assert.equal(paths.size, 1, 'one press loader serves the publication');
  return [...paths][0];
}
export function seedPress(out, edit) {
  return seedChunk(out, pressModule(out), edit);
}

// Keep the module address and bind only the seeded document to the edited bytes.
export function seedChunk(out, path, edit) {
  const source = readFileSync(join(out, path), 'utf8');
  const body = edit(source);
  assert.notEqual(body, source, 'the seed changes the module');
  const digest = chunkDigest(body);
  return {path, body, seal: html => reseal(html, path, digest) ?? html};
}
// Records each navigate listener a page attaches, so a check presses only once a door is open,
// and a refused press loader, whose import rejects unhandled.
export function countDoors() {
  const add = self.navigation?.addEventListener;
  self.doors = 0;
  addEventListener('unhandledrejection', () => { self.doorRefused = true; });
  if (add) navigation.addEventListener = function(type, ...rest) {
    if (type === 'navigate') self.doors++;
    return add.call(this, type, ...rest);
  };
}

export function publishLiteral(work, name, source, cli, dev = false) {
  const app = join(work, name);
  mkdirSync(app);
  writeFileSync(join(app, 'app.contract'), source);
  writeFileSync(join(app, 'app.json'), manifest);
  const out = join(app, 'site');
  const run = Bun.spawnSync([cli, '--static-web', 'build', app, '--out', out, '--json',
    ...(dev ? ['--dev'] : [])], {cwd: root});
  assert.ok(run.stdout.length, run.stderr.toString());
  const result = JSON.parse(run.stdout.toString());
  if (result.exit_code !== 0) return {ok: false, findings: result.findings.map(finding => finding.message.replaceAll(app, '.'))};
  return {ok: true, out, regions: result.result.regions, findings: result.findings,
    routes: JSON.parse(readFileSync(join(out, 'routes.json')))};
}

export async function inBrowser(browser, site, mode, run, {csp, coarse, init, transfer, document} = {}) {
  assert.equal(site.ok, true, JSON.stringify(site.findings));
  const documents = [], transfers = [];
  const server = Bun.serve({hostname: '127.0.0.1', port: 0, fetch(request) {
    const url = new URL(request.url);
    if (url.pathname === '/favicon.ico') return new Response(null, {status: 204});
    if (url.pathname.startsWith('/regions/') && !site.routes.some(row => row.pattern === url.pathname)) {
      transfers.push(url.pathname);
      const response = transfer?.(url.pathname, request);
      if (response) return response;
      return new Response(Bun.file(join(site.out, url.pathname)), {headers: {'content-type': 'text/javascript'}});
    }
    const row = documentFor(site.routes, url.pathname + url.search);
    documents.push(url.pathname + url.search);
    return new Response(Bun.file(join(site.out, document?.(url.pathname) ?? row.document)), {status: row.status ?? 200,
      headers: {'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store',
        ...(csp ? {'content-security-policy': csp === true ? "script-src 'self' 'unsafe-inline'" : csp} : {})}});
  }});
  const context = await browser.newContext({hasTouch: !!coarse, colorScheme: 'light'});
  try {
    const page = await context.newPage();
    page.setDefaultTimeout(1800);
    const errors = [];
    page.on('pageerror', error => errors.push(error.message.replaceAll(server.url.origin, 'ORIGIN')));
    if (mode === 'without-navigation') await page.addInitScript(() => { delete window.navigation; });
    if (mode === 'native') await page.addInitScript(() => {
      NavigateEvent.prototype.intercept = function() {};
    });
    if (mode === 'without-precommit') await page.addInitScript(() => {
      delete window.NavigationPrecommitController;
      const intercept = NavigateEvent.prototype.intercept;
      NavigateEvent.prototype.intercept = function(options) {
        if (Object.hasOwn(options, 'precommitHandler')) throw new Error('precommitHandler is forbidden');
        return intercept.call(this, options);
      };
    });
    if (init) await page.addInitScript(init);
    await page.addInitScript(countDoors);
    // A press document's door opens once its press loader runs; a refusing guard imports none.
    const open = async (path = '/', {waitDoor = true} = {}) => {
      const response = await page.goto(new URL(path, server.url).href);
      const file = document?.(path) ?? documentFor(site.routes, path).document;
      if (waitDoor && /const regionPress="regions\/|import\("regions\//.test(readFileSync(join(site.out, file), 'utf8'))) await page.waitForFunction(() =>
        self.doors > 0 || self.doorRefused || !self.navigation);
      return response;
    };
    return await run({page, open, errors, documents, transfers});
  } finally {
    await context.close();
    server.stop(true);
  }
}

export async function clickRoute(page, id, destination) {
  await page.getByTestId(id).click();
  await page.getByTestId(destination).waitFor();
}
