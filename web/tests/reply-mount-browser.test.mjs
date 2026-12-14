import {test} from 'bun:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {existsSync, mkdtempSync, readFileSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {suiteBrowser} from '../../tools/browser/launch.mjs';
import {documentFor} from './routes-publication.mjs';
import {seed} from './sources-seeds.mjs';

const root = resolve(import.meta.dir, '../..');
const complete = 'const complete=deliver;';
const declaration = 'function deliver(capability,reply){';
const probe = (shared) => `
const trace=window.replyTrace, connected=Object.getOwnPropertyDescriptor(Node.prototype,'isConnected').get;
let reads=0;
Object.defineProperty(r,'isConnected',{get(){reads++;return connected.call(r);}});
Object.assign(trace,{
  mount:r, reads:()=>reads, connected:()=>connected.call(r),
  state:()=>({
    tickets:Object.fromEntries((book instanceof WeakMap ? capabilities : [...book.keys()]).map(c=>[c.ticket,book.get(c).status])),
    resources:resources.map(row=>[row.value,row.pending,row.failed,row.failure,row.active?.capability?.ticket]),
    mutations:typeof mutations==='undefined'?[]:mutations.map(row=>[row.value,row.pending,row.failed,row.failure,row.active.map(e=>e.capability?.ticket),row.waiting.length]),
    dom:r.innerHTML,
  })
});
${shared ? 'const deliverReply=deliver;function complete(capability,reply){' : declaration}
  const forced=!!book.get(capability)?.forced, before=reads, result=deliverReply(capability,reply);
  trace.answers.push({ticket:capability.ticket,kind:reply.kind||'Response',status:reply.status??null,forced,result,reads:reads-before});
  return result;
}
${shared ? '' : 'function deliverReply(capability,reply){'}`;

const note = {id: 'a', title: 'Arrived'};
const get = (path, body) => ({method: 'GET', path, body});
const write = (path, body, method = 'PATCH') => ({method, path, body});
const notes = get('/notes', [note]);
const save = write('/notes/a', note);
const needle = get('/read/needle', {title: 'Arrived'});
const late = get('/rows', 'Arrived');
const rows = [
  {name: 'late', fixture: 'late', target: late},
  {name: 'expr', fixture: 'expr', target: get('/rows', [])},
  {name: 'saves GET', fixture: 'saves', target: notes},
  {name: 'saves PATCH', fixture: 'saves', setup: [notes, 'save'], target: save},
  {name: 'saves forced GET', fixture: 'saves', setup: [notes, 'save', save], target: notes, forced: true},
  {name: 'keyed GET', fixture: 'keyed', target: get('/read/a', 'A')},
  {name: 'mutation only', fixture: 'send', setup: ['save'], target: write('/write', 'Arrived')},
  {name: 'routed item GET', fixture: 'routed', address: '/items/7?q=blue', target: get('/api/item/7', {value: 'Arrived'})},
  {name: 'routed reuse forced GET', fixture: 'reuse', setup: ['query', needle, 'save', write('/write/needle', {title: 'Saved'}, 'POST')], target: needle, forced: true},
  ...[503, 'Network', 'Timeout'].map(outcome => ({name: String(outcome), fixture: 'saves', target: {...notes, outcome}})),
];

async function within(read, message) {
  for (let attempt = 0; attempt < 400; attempt++) {
    const value = await read();
    if (value) return value;
    await Bun.sleep(10);
  }
  throw Error(message);
}

function instrumentation(text, active) {
  // The shared library owns the guard. Its caller owns the mount and ticket book.
  if (!text.includes(declaration)) {
    if (text.includes(complete)) return seed(text, complete, probe(true));
    // Check the published digest before pinning the browser to the instrumented bytes.
    return text.replace(/"\/regions\/([\w-]{43})\.js":"sha256-\1"/g, (pin, digest) => {
      const module = readFileSync(join(active.site, 'regions', digest + '.js'), 'utf8');
      const hash = data => createHash('sha256').update(data).digest('base64url');
      assert.equal(hash(module), digest);
      return pin.replace('sha256-' + digest, 'sha256-' + hash(instrumentation(module, active)));
    });
  }
  const shared = text.includes('function regionLibrary($c){');
  const read = shared ? '$c.r.isConnected' : 'r.isConnected';
  const guard = `if(!${read})return 'OwnerGone';`;
  active.printer = text.includes('function decodeReply(') ? 'transactional' : 'compact';
  active.guard = guard;
  const check = active.mistake === 'twice' ? `void ${read};${guard}` : active.mistake ?? guard;
  text = seed(text, guard, check);
  return shared ? text : seed(text, declaration, probe(false));
}

test('every reply printer refuses a detached mount in release and development', async () => {
  const fixtureDir = mkdtempSync(join(tmpdir(), 'exact-reply-mount-'));
  let active, browser;
  const server = Bun.serve({
    hostname: '127.0.0.1', port: 0,
    async fetch(req) {
      const url = new URL(req.url), address = url.pathname + url.search;
      if (active.requests.has(address) || active.effectPaths.has(url.pathname)) {
        const reply = Promise.withResolvers();
        const queue = active.requests.get(address) ?? [];
        active.requests.set(address, queue);
        queue.push({method: req.method, reply});
        return reply.promise;
      }
      const path = url.pathname.endsWith('.js')
        ? url.pathname.slice(1)
        : active.routes ? documentFor(active.routes, address).document : 'index.html';
      const file = join(active.site, path);
      if (!existsSync(file)) return new Response(null, {status: 404});
      const text = readFileSync(file, 'utf8');
      return new Response(instrumentation(text, active), {
        headers: {'Content-Type': file.endsWith('.js') ? 'text/javascript' : 'text/html'},
      });
    },
  });
  try {
    const build = Bun.spawn([
      'cargo', 'test', '-q', '-p', 'exact-static-web', '--test', 'reply_mount',
      'publish_reply_mount_matrix', '--', '--ignored', '--exact',
    ], {
      cwd: root, env: {...process.env, EXACT_REPLY_MOUNT_ORIGIN: server.url.origin, EXACT_REPLY_MOUNT_DIR: fixtureDir},
      stdout: 'inherit', stderr: 'inherit',
    });
    assert.equal(await build.exited, 0);
    browser = await suiteBrowser();
    const observations = [], failures = [];

    async function exercise(mode, row, lifetime = 'detached', mistake, retained = 0) {
      const {fixture, name, setup = [], target} = row;
      const site = join(fixtureDir, 'sites', fixture, mode);
      const routesFile = join(site, 'routes.json');
      const effectPaths = new Set([target, ...setup.filter(x => typeof x !== 'string')].map(x => x.path));
      if (fixture === 'keyed') effectPaths.add('/read/b');
      if (fixture === 'routed') for (const path of ['/api/extra/7', '/api/followup/Arrived']) effectPaths.add(path);
      if (fixture === 'saves') effectPaths.add('/notes');
      active = {site, effectPaths, mistake, requests: new Map(),
        routes: existsSync(routesFile) ? JSON.parse(readFileSync(routesFile, 'utf8')) : null};
      const context = await browser.newContext();
      const page = await context.newPage();
      page.setDefaultTimeout(5000);
      const errors = [];
      page.on('pageerror', error => errors.push(error.message));
      await page.addInitScript(() => { window.replyTrace = {answers: []}; });
      if (target.outcome === 'Timeout') {
        await page.addInitScript(path => {
          const fetchNative = window.fetch, timeout = new AbortController();
          window.expireReply = () => timeout.abort(new DOMException('Reply timed out', 'TimeoutError'));
          window.fetch = (url, options) => fetchNative(url, new URL(url, location.href).pathname === path
            ? {...options, signal: AbortSignal.any([options.signal, timeout.signal])} : options);
        }, target.path);
      }
      if (target.outcome === 'Network') {
        await page.route('**' + target.path, async route => {
          await page.evaluate(() => new Promise(resolve => { window.rejectReply = resolve; }));
          await route.abort('failed');
        });
      }
      const count = () => page.evaluate(() => replyTrace.answers.length);
      const served = new Map();
      async function respond(answer) {
        const nth = served.get(answer.path) ?? 0;
        const request = await within(() => active.requests.get(answer.path)?.[nth], 'missing request ' + answer.path);
        assert.equal(request.method, answer.method);
        served.set(answer.path, nth + 1);
        if (answer.outcome !== 'Timeout') request.reply.resolve(Response.json(answer.body, {status: answer.outcome ?? 200}));
      }
      const resultAt = index => within(() => page.evaluate(i => replyTrace.answers[i], index), 'missing reply');
      try {
        await page.goto(new URL(row.address ?? '/', server.url).href);
        await within(async () => {
          assert.deepEqual(errors, [], name);
          return page.evaluate(() => !!replyTrace.mount);
        }, 'missing mount');
        for (const step of setup) {
          if (step === 'query') await page.getByTestId('query').fill('needle');
          else if (step === 'save') await page.getByTestId('save').click();
          else {
            const index = await count();
            await respond(step);
            assert.equal((await resultAt(index)).result, 'Accepted', 'connected prerequisite');
          }
        }
        if (target.outcome === 'Network') {
          await within(() => page.evaluate(() => !!window.rejectReply), 'missing intercepted request');
        } else {
          const nth = served.get(target.path) ?? 0;
          await within(() => active.requests.get(target.path)?.[nth], 'missing pending ' + target.path);
        }
        const index = await count();
        const before = await page.evaluate(({lifetime, retained}) => {
          const trace = replyTrace, {mount} = trace;
          const parent = mount.parentNode;
          if (mount.querySelector('[data-testid=mount-marker]')?.textContent === '/*resource.mount*/') trace.marker = true;
          mount.append(...Array.from({length: retained}, () => document.createElement('i')));
          const state = trace.state();
          trace.changes = new MutationObserver(records => { trace.writes += records.length; });
          trace.writes = 0;
          trace.changes.observe(mount, {attributes: true, childList: true, characterData: true, subtree: true});
          if (lifetime === 'persisted') dispatchEvent(new PageTransitionEvent('pagehide', {persisted: true}));
          if (lifetime !== 'persisted' && lifetime !== 'connected') mount.remove();
          trace.reattach = () => parent.appendChild(mount);
          if (lifetime === 'moved') trace.reattach();
          return state;
        }, {lifetime, retained});
        const start = performance.now();
        if (target.outcome === 'Network') await page.evaluate(() => { window.rejectReply(); });
        else if (target.outcome === 'Timeout') await page.evaluate(() => { window.expireReply(); });
        else await respond(target);
        const delivery = await resultAt(index);
        const after = await page.evaluate(() => ({
          ...replyTrace.state(), connected: replyTrace.connected(),
          writes: replyTrace.writes + replyTrace.changes.takeRecords().length,
        }));
        const {printer, guard: inserted} = active;
        const reading = {mode, name, lifetime, printer, inserted, ...delivery,
          before: before.tickets[delivery.ticket], after: after.tickets[delivery.ticket] ?? 'Removed',
          changed: after.writes > 0, retained, ms: +(performance.now() - start).toFixed(2)};
        observations.push(reading);
        assert.deepEqual(errors, [], name);
        assert.equal(reading.before, 'Pending', name);
        assert.equal(delivery.kind, typeof target.outcome === 'string' ? target.outcome : 'Response', name);
        if (target.outcome === 503) assert.equal(delivery.status, 503);
        if (row.forced) {
          assert.equal(active.requests.get(target.path).length, 2);
          assert.equal(delivery.forced, true, 'refetch carries forced admission');
        }
        if (fixture === 'late') assert.equal(await page.evaluate(() => replyTrace.marker), true);
        const detached = lifetime === 'detached' || lifetime === 'reattached';
        if (detached) {
          assert.equal(delivery.result, 'OwnerGone', 'detached verdict');
          assert.equal(delivery.reads, 1, 'mount connectivity reads per reply');
          assert.deepEqual(after, {...before, connected: false, writes: 0}, 'detached records');
        } else {
          assert.equal(delivery.result, 'Accepted', 'connected verdict');
          assert.equal(reading.after, mode === 'release' && printer === 'transactional' ? 'Removed' : 'Consumed', 'connected ticket');
          if (fixture === 'late') {
            assert.equal(await page.getByTestId('answer').textContent(), 'Arrived');
            assert.equal(await page.getByTestId('pending').textContent(), 'false');
          } else if (name === 'routed item GET') {
            assert.equal(await page.getByTestId('first').textContent(), 'Arrived');
          }
        }
        if (lifetime === 'reattached') {
          await page.evaluate(() => replyTrace.reattach());
          await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
          assert.equal(await page.getByTestId('pending').textContent(), 'true');
          assert.equal(await page.getByTestId('answer').textContent(), '');
          assert.equal(active.requests.get(target.path).length, 1);
          assert.equal(await count(), 1);
        }
      } finally {
        for (const requests of active.requests.values()) {
          for (const request of requests) request.reply.resolve(new Response(null, {status: 503}));
        }
        await context.close();
      }
    }

    async function check(mode, row, lifetime, retained = 0, mistake, failure) {
      try {
        const run = exercise(mode, row, lifetime, mistake, retained);
        if (failure) await assert.rejects(run, failure);
        else await run;
      } catch (error) {
        failures.push(`${mode} ${row.name} ${lifetime} ${failure ?? ''}: ${error.stack}`);
      }
    }

    for (const mode of ['release', 'development']) {
      for (const row of rows) {
        await check(mode, row, 'detached');
        await check(mode, row, 'detached', 0, '', /detached verdict/);
        for (const retained of [2, 32]) await check(mode, row, 'detached', retained);
      }
      for (const lifetime of ['moved', 'persisted', 'reattached']) await check(mode, rows[0], lifetime);
      await check(mode, rows[7], 'connected');
      for (const row of [rows[0], rows[2], rows[8]]) {
        await check(mode, row, 'detached', 32, 'twice', /mount connectivity reads per reply/);
      }
    }
    for (const row of observations) console.info('REPLY_MOUNT=' + JSON.stringify(row));
    assert.deepEqual(failures, []);
  } finally {
    await browser?.close();
    server.stop(true);
    rmSync(fixtureDir, {recursive: true, force: true});
  }
}, 300000);
