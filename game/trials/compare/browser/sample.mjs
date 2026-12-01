import { assertBunVersion } from '../../../web/bun-pin.mjs';
assertBunVersion();
import assert from 'node:assert/strict';
import { cp, copyFile, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { loadavg } from 'node:os';
import { execFileSync } from 'node:child_process';
const { chromium } = await import('../../../../tools/browser/launch.mjs');
import { Steps } from '../../../web/tests/steps.mjs';
const { serve } = await import('../../../web/build.mjs');

const [source, named, output, cell = '5', framesArg = '600', intervalArg = '100'] = process.argv.slice(2);
assert(source && named && output, 'pass a built page, its named wasm and an output path');
const frames = Number(framesArg), interval = Number(intervalArg);
assert([frames, interval].every(n => Number.isSafeInteger(n) && n > 0));
const dist = resolve(`game/trials/compare/browser/target/sample-${process.pid}`);
await mkdir(dist, { recursive: true }); await cp(source, dist, { recursive: true });
await copyFile(named, `${dist}/fixture.wasm`);
let worker = await readFile(`${dist}/worker.mjs`, 'utf8');
const seam = 'for (let i = 0; i < warm + frames; i++) {';
assert.equal(worker.split(seam).length, 2);
worker = worker.replace(seam, `${seam}
      if (i === warm) { postMessage({ ready: true }); await new Promise(resolve => onmessage = resolve); }`);
// Keep the synchronous frame and its clock reads identifiable in the worker's profile.
const start = worker.indexOf('const t0 = performance.now();');
const row = 'if (i >= warm) rows.push(';
const finish = worker.indexOf(';', worker.indexOf(row, start)) + 1;
assert(start >= 0 && finish > start && worker.indexOf(row, start) < finish);
const runFrame = worker.slice(start, finish);
worker = worker.slice(0, start) + 'sampleFrame(i);' + worker.slice(finish);
worker = worker.replace(seam, `function sampleFrame(i) {
${runFrame}
}
${seam}`);
const clock = source => 'function readFrameClock() { return performance.now(); }\n' + source.replaceAll('performance.now()', 'readFrameClock()');
await writeFile(`${dist}/worker.mjs`, clock(worker));
const ring = `${dist}/ring/ring.mjs`;
await writeFile(ring, clock(await readFile(ring, 'utf8')));
const args = JSON.parse(await readFile(`${dist}/arguments.json`, 'utf8'))[Number(cell)];
const server = serve(0, dist, path => (path === '/' || path === '/worker.mjs') && new Response(Bun.file(`${dist}/${path === '/' ? 'index.html' : 'worker.mjs'}`), {
  headers: { 'Content-Type': path === '/' ? 'text/html' : 'text/javascript', 'Cross-Origin-Embedder-Policy': 'require-corp', 'Cross-Origin-Opener-Policy': 'same-origin' },
}));
const steps = new Steps(), selected = chromium({ needs: ['gpu'] });
assert(!selected.unavailable, selected.unavailable);
try {
  await steps.launch(selected.executable, 'profile');
  const page = await steps.browser.newPage(), cdp = await steps.browser.contexts()[0].newCDPSession(page);
  let session, next = 0; const pending = new Map();
  cdp.on('Target.attachedToTarget', event => { if (event.targetInfo.type === 'worker') session = event.sessionId; });
  cdp.on('Target.receivedMessageFromTarget', event => {
    const message = JSON.parse(event.message); pending.get(message.id)?.(message); pending.delete(message.id);
  });
  const send = (method, params = {}) => new Promise((resolve, reject) => {
    const id = ++next; pending.set(id, reply => reply.error ? reject(Error(JSON.stringify(reply.error))) : resolve(reply.result));
    cdp.send('Target.sendMessageToTarget', { sessionId: session, message: JSON.stringify({ id, method, params }) }).catch(reject);
  });
  await cdp.send('Target.setAutoAttach', { autoAttach: true, waitForDebuggerOnStart: false, flatten: false });
  await page.goto(`http://127.0.0.1:${server.port}`);
  await page.evaluate(({args, frames}) => {
    const worker = window.worker = new Worker('./worker.mjs', { type: 'module' });
    window.ready = false;
    window.result = new Promise((resolve, reject) => {
      worker.onmessage = ({ data }) => data.ready ? window.ready = true : data.error ? reject(Error(data.error)) : resolve(data);
      worker.onerror = event => reject(Error(event.message));
    });
    const canvas = document.querySelector('canvas').transferControlToOffscreen();
    worker.postMessage({ canvas, args, warm: 60, frames, seed: '' }, [canvas]);
  }, {args, frames});
  await page.waitForFunction(() => window.ready, null, { timeout: 60000 });
  const startLoad = loadavg()[0];
  await send('Profiler.enable'); await send('Profiler.setSamplingInterval', { interval }); await send('Profiler.start');
  await page.evaluate(() => window.worker.postMessage('run'));
  await page.evaluate(() => window.result);
  const { profile } = await send('Profiler.stop');
  console.log(JSON.stringify({ frames, interval, samples: profile.samples.length, load: [startLoad, loadavg()[0]] }));
  await writeFile(output, JSON.stringify(profile));
  const names = execFileSync('c++filt', { input: profile.nodes.map(n => n.callFrame.functionName || '(anonymous)').join('\n'), encoding: 'utf8', maxBuffer: 8 * 1024 * 1024 }).trim().split('\n');
  const byId = new Map(profile.nodes.map((node, i) => [node.id, { ...node, name: names[i] }])), parents = new Map();
  for (const node of profile.nodes) for (const child of node.children ?? []) parents.set(child, node.id);
  const own = new Map(), inclusive = new Map();
  for (let i = 0; i < profile.samples.length; i++) {
    const id = profile.samples[i], dt = profile.timeDeltas[i];
    own.set(id, (own.get(id) ?? 0) + dt);
    for (let at = id; at; at = parents.get(at)) inclusive.set(at, (inclusive.get(at) ?? 0) + dt);
  }
  assert(profile.samples.length > 0);
  for (const [id, us] of [...own].sort((a, b) => b[1] - a[1]).slice(0, 35)) {
    console.log(JSON.stringify({ selfUs: us, inclusiveUs: inclusive.get(id), function: byId.get(id).name }));
  }
} finally { if (steps.child) await steps.close('cleanup'); server.stop(true); await rm(dist, { recursive: true, force: true }); }
