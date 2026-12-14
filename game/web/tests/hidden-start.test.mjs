import { test } from 'bun:test';
import assert from 'node:assert/strict';
import { readFile, mkdtemp, readdir, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { resolve } from 'node:path';
import { chromium } from '../../../tools/browser/launch.mjs';
import { launchBrowser as launchGpuBrowser } from '../../../gpu/web/check.mjs';
import { Owner } from '../../scripts/check-owner.mjs';
import { rawBrowser, ownedServer } from '../../scripts/check-resources.mjs';

const hostSource = await readFile('game/web/host.mjs', 'utf8');
const worker = `
import { RingDevice } from '/gpu/ring/ring.mjs';
import { encodeFrame } from '/gpu/ring/tests/frame-codec.mjs';
let device, buffers = [];
onmessage = async ({data}) => {
  if (data.type === 'start') {
    const adapter = await navigator.gpu.requestAdapter(), raw = await adapter.requestDevice();
    const create = raw.createBuffer.bind(raw);
    raw.createBuffer = desc => { const buffer = create(desc); buffers.push(buffer); return buffer; };
    device = new RingDevice(raw);
    device.submit_bytes(1n, encodeFrame({commands:[{name:'CreateBuffer',handle:{index:1,generation:1},desc:{size:320000n,usage:2}}],bytes:new Uint8Array()}));
    while(device.pending()) { device.poll(); await new Promise(resolve => setTimeout(resolve, 0)); }
    await fetch('/gate');
  }
  if (data.type === 'suspend') device.hold(data.value);
  if (data.type === 'stop') device.free();
  postMessage({type:'reply',id:data.id,result:{mapped:buffers.filter(b=>b.mapState==='mapped').length}});
};`;

export async function hiddenStart(inFlight, seed = false, { choose = chromium, temporary = tmpdir(), acquired = () => {} } = {}) {
  let reached, release;
  const waiting = new Promise(resolve => { reached = resolve; });
  let host = hostSource.replace('PAGE_KEYS_SETUP', 'const keys = {};');
  if (seed) host = host.replace("if (document.hidden || workerOptions.hidden) await request('suspend', { value: document.hidden });", '');
  host = 'const LOOKS = false, FRAME_RATE = false, SOUND = false, ASSETS = false, MARKS = false, BRIDGE = false, EMBED = false, GAMEPAD = false;\n' + host;
  const owner = new Owner();
  const result = await owner.run(async () => {
    const server = await ownedServer(owner, () => Bun.serve({ port: 0, fetch: async request => {
      const path = new URL(request.url).pathname;
      if (path === '/gate') { reached(); return new Promise(resolve => { release = () => resolve(new Response('ready')); }); }
      const body = path === '/' ? '<!doctype html><canvas style="width:32px;height:32px"></canvas>'
        : path === '/host.mjs' ? host : path === '/worker.mjs' ? worker
        : path === '/record.mjs' ? 'export const record = (type, data) => ({ type, ...data });'
        : path.startsWith('/gpu/') ? Bun.file(resolve('.' + path)) : '';
      return new Response(body, { headers: { 'Content-Type': path.endsWith('.mjs') ? 'text/javascript' : 'text/html' } });
    } })).ready;
    acquired({ port: server.port });
    const selected = choose({ needs: ['gpu'] }); assert(!selected.unavailable, selected.unavailable);
    const raw = await rawBrowser(owner, selected.executable, { temporary, name: 'hidden-start', args: ['--enable-unsafe-webgpu'], acquired: value => acquired({ port: server.port, ...value }) });
    const send = raw.send;
    try {
      const other = await send('Target.createTarget', { url: 'about:blank' });
      const page = await send('Target.createTarget', { url: 'about:blank', background: true });
      const { sessionId } = await send('Target.attachToTarget', { targetId: page.targetId, flatten: true });
      const evaluate = async expression => {
        const result = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true }, sessionId);
        assert(!result.exceptionDetails, JSON.stringify(result.exceptionDetails)); return result.result.value;
      };
      await send('Page.navigate', { url: `http://127.0.0.1:${server.port}/` }, sessionId);
      for (let i = 0; i < 2400 && !await evaluate('!!document.querySelector("canvas")'); i++) await Bun.sleep(25);
      await send('Target.activateTarget', { targetId: inFlight ? page.targetId : other.targetId });
      await evaluate('window.opened = import("./host.mjs").then(m => m.open(document.querySelector("canvas"))); void 0');
      await waiting;
      await send('Target.activateTarget', { targetId: other.targetId });
      assert.equal(await evaluate('document.hidden'), true, 'native page visibility is hidden');
      release();
      const state = await evaluate('(async () => (await window.opened).state())()');
      assert.equal(state.mapped, 0, 'hidden start keeps nothing mapped');
      await send('Target.activateTarget', { targetId: page.targetId });
      await evaluate('(async () => { const game = await window.opened; await game.barrier(); await game.close(); })()');
      await send('Browser.close');
      await raw.child.exited;
    } finally {
      release?.();
      await raw.close();
    }
  });
  if (result.error) throw result.error;
  assert.equal(result.status, 0, JSON.stringify(result.unreleased));
}
for (const inFlight of [false, true]) test(`page starts hidden, start in flight=${inFlight}`, () => hiddenStart(inFlight), 60000);
test('a listener without its initial state read is refused', async () => {
  await assert.rejects(hiddenStart(false, true), /hidden start keeps nothing mapped/);
}, 60000);
test('an unavailable browser releases the server and starts no profile acquisition', async () => {
  const temporary = await mkdtemp(`${tmpdir()}/hidden-start-refusal-`); let owned = {};
  try {
    await assert.rejects(hiddenStart(false, false, { temporary, choose: () => ({ unavailable: 'no eligible browser' }), acquired: value => { owned = value; } }), /no eligible browser/);
    await assert.rejects(fetch(`http://127.0.0.1:${owned.port}`, { signal: AbortSignal.timeout(1000) }), 'server stopped');
    assert.deepEqual(await readdir(temporary), [], 'browser profile removed');
  } finally { await rm(temporary, { recursive: true, force: true }); }
});
test('a GPU browser spawn failure removes its acquired profile', async () => {
  const temporary = await mkdtemp(`${tmpdir()}/gpu-start-refusal-`); let owned = {};
  try {
    await assert.rejects(launchGpuBrowser('/no/eligible/browser', [], { temporary, acquired: value => { owned = value; } }));
    assert(owned.profile, 'the profile existed before launch');
    assert.deepEqual(await readdir(temporary), [], 'GPU browser profile removed');
  } finally { await rm(temporary, { recursive: true, force: true }); }
});
