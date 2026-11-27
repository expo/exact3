import assert from 'node:assert/strict';
import { chromium } from '../../../../tools/browser/launch.mjs';
import { rawBrowser, ownedServer } from '../../../scripts/check-resources.mjs';

// Native tab visibility, without an automation focus override. The clock is
// supplied at the worker boundary, before its first start and every later request.
export async function hidden(origin, owner) {
  let reading, requested, release;
  const moduleAsked = new Promise(resolve => { requested = resolve; });
  const moduleReady = new Promise(resolve => { release = resolve; });
  const server = await ownedServer(owner, () => Bun.serve({ port: 0, fetch: async request => {
    const path = new URL(request.url).pathname;
    if (path === '/fixture.wasm') { requested(); await moduleReady; }
    const response = await fetch(origin + path);
    if (!['/index.html', '/worker.mjs'].includes(path)) return response;
    let body = await response.text();
    if (path === '/worker.mjs') body = "let wall = 1800000000000; Date.now = () => wall; addEventListener('message', e => { if (e.data.testClock !== undefined) { wall = e.data.testClock; e.stopImmediatePropagation(); } });\n" + body;
    else body = body.replace('<meta charset="utf-8">', `<meta charset="utf-8"><script>
      const OriginalWorker = Worker; window.workers = [];
      window.Worker = class extends OriginalWorker { constructor(...args) { super(...args); window.workers.push(this); } };
      window.clock = ms => { for (const w of window.workers) w.postMessage({ testClock: 1800000000000 + ms }); };
    </script>`);
    return new Response(body, { headers: { 'Content-Type': path.endsWith('.mjs') ? 'text/javascript' : 'text/html' } });
  } })).ready;
  const selected = chromium({ needs: ['gpu'] }); assert(!selected.unavailable, selected.unavailable);
  const raw = await rawBrowser(owner, selected.executable, { name: 'away-visibility', args: ['--enable-unsafe-webgpu'] });
  try {
    const other = await raw.send('Target.createTarget', { url: 'about:blank' });
    const { targetId } = await raw.send('Target.createTarget', { url: `http://127.0.0.1:${server.port}/index.html?held`, background: true });
    const { sessionId } = await raw.send('Target.attachToTarget', { targetId, flatten: true });
    const evaluate = async expression => {
      const r = await raw.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true }, sessionId);
      assert(!r.exceptionDetails, JSON.stringify(r.exceptionDetails)); return r.result.value;
    };
    const deadline = performance.now() + 60000;
    while (!await evaluate('!!window.game')) { assert(performance.now() < deadline, 'page startup watchdog'); await Bun.sleep(25); }
    assert.equal(await evaluate('document.hidden'), true, 'the garden starts hidden');
    await moduleAsked;
    await raw.send('Target.activateTarget', { targetId });
    assert.equal(await evaluate('document.hidden'), false, 'the page is shown while startup waits');
    release();
    await evaluate('(async () => { const g = await window.game; await g.advance(1); })()');
    await evaluate('(async () => { const g = await window.game; await g.barrier(); await g.draw(1); await g.keep(); })()');
    await raw.send('Target.activateTarget', { targetId: other.targetId });
    assert.equal(await evaluate('document.hidden'), true);
    const tick = await evaluate('(async () => { const g = await window.game; await g.barrier(); clock(3600000); await g.keep(); return String((await g.state()).tick); })()');
    await raw.send('Target.activateTarget', { targetId });
    assert.equal(await evaluate('document.hidden'), false);
    const before = await evaluate('(async () => { const g = await window.game; await g.barrier(); return String((await g.state()).tick); })()');
    assert.equal(before, tick, 'the hour is admitted before a tick');
    reading = await evaluate('(async () => { const g = await window.game; await g.advance(1); await g.draw(1); await g.barrier(); return document.querySelector("#notes").textContent; })()');
    assert.match(reading, /away, 60 min 0 s passed/, 'the actual hidden hour reaches the garden');
    await evaluate('(async () => { await (await window.game).close(); })()');
    await raw.send('Browser.close'); await raw.child.exited;
  } finally { release(); await raw.close(); }
  return reading;
}

// The first GPU completion is held after restoration, while initial uploads wait.
export async function starting(origin, owner, mode) {
  let reached, release, clockRead;
  const clocked = new Promise(resolve => { clockRead = resolve; });
  const waiting = new Promise(resolve => { reached = resolve; }), gate = new Promise(resolve => { release = resolve; });
  const server = await ownedServer(owner, () => Bun.serve({ port: 0, fetch: async request => {
    const path = new URL(request.url).pathname;
    if (path === '/clocked') { clockRead(); return new Response('read'); }
    if (path === '/upload-gate') { reached(); await gate; return new Response('ready'); }
    const response = await fetch(origin + path);
    if (!['/index.html', '/worker.mjs'].includes(path)) return response;
    let body = await response.text();
    if (path === '/worker.mjs') body = `let testWall = 1800000000000; Date.now = () => testWall;
      addEventListener('message', e => { if (e.data.testClock !== undefined) { testWall = e.data.testClock; e.stopImmediatePropagation(); fetch('/clocked'); } });
      const complete = GPUDevice.prototype.popErrorScope; let firstUpload = true;
      GPUDevice.prototype.popErrorScope = function(...args) { const done = complete.apply(this, args); if (!firstUpload) return done; firstUpload = false; return done.then(async value => { await fetch('/upload-gate'); return value; }); };
      ` + body;
    else body = body.replace('<meta charset="utf-8">', `<meta charset="utf-8"><script>
      const Base = Worker; window.workers = []; window.Worker = class extends Base { constructor(...args) { super(...args); workers.push(this); } };
      window.clock = () => workers.forEach(w => w.postMessage({ testClock: 1800003600000 }));
    </script>`);
    return new Response(body, { headers: { 'Content-Type': path.endsWith('.mjs') ? 'text/javascript' : 'text/html' } });
  } })).ready;
  const selected = chromium({ needs: ['gpu'] }); assert(!selected.unavailable, selected.unavailable);
  const raw = await rawBrowser(owner, selected.executable, { name: 'away-startup', args: ['--enable-unsafe-webgpu'] });
  try {
    const other = await raw.send('Target.createTarget', { url: 'about:blank' });
    const { targetId } = await raw.send('Target.createTarget', { url: 'about:blank' });
    await raw.send('Target.activateTarget', { targetId });
    const { sessionId } = await raw.send('Target.attachToTarget', { targetId, flatten: true });
    const evaluate = async expression => {
      const r = await raw.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true }, sessionId);
      assert(!r.exceptionDetails, JSON.stringify(r.exceptionDetails)); return r.result.value;
    };
    await raw.send('Page.navigate', { url: `http://127.0.0.1:${server.port}/index.html?held` }, sessionId);
    await waiting;
    assert.equal(await evaluate('document.hidden'), false, 'startup begins visible');
    if (mode !== 'visible') await raw.send('Target.activateTarget', { targetId: other.targetId });
    if (mode === 'freeze') {
      await raw.send('Page.setWebLifecycleState', { state: 'frozen' }, sessionId);
      await raw.send('Page.setWebLifecycleState', { state: 'active' }, sessionId);
    }
    await evaluate('clock()'); await clocked; release();
    await evaluate('window.game');
    if (mode !== 'visible') {
      const error = await evaluate('(async () => { try { await (await game).advance(1); } catch (e) { return e.message; } })()');
      assert.match(error, /session suspended/, 'startup finishes hidden');
      await raw.send('Target.activateTarget', { targetId });
    }
    assert.equal(await evaluate('document.hidden'), false, `${mode}: the startup page is shown before ticking`);
    const reading = await evaluate('(async () => { const g = await game; await g.barrier(); await g.advance(1); await g.draw(1); await g.barrier(); return document.querySelector("#notes").textContent; })()');
    assert.equal((reading.match(/away, 60 min 0 s passed/g) ?? []).length, 1, `${mode}: the startup hour is told once`);
    await evaluate('(async () => { await (await game).close(); })()');
    await raw.send('Browser.close'); await raw.child.exited;
    return reading;
  } finally { release(); await raw.close(); }
}
