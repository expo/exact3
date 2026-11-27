import assert from 'node:assert/strict';
import { checkPage } from '../../../web/tests/page.mjs';

// The development instrument wraps the actual worker's wasm calls, including minified deliveries.
const instrument = `
let freed = false, afterFree = 0, releases = 0;
const NativeInstance = WebAssembly.Instance, nativePost = postMessage;
WebAssembly.Instance = new Proxy(NativeInstance, { construct(target, args) {
  const instance = Reflect.construct(target, args), exports = { ...instance.exports };
  for (const [name, value] of Object.entries(exports)) if (typeof value === 'function') exports[name] = (...args) => {
    if (freed) afterFree++;
    const result = value(...args);
    if (name === 'session_free') { freed = true; releases++; }
    return result;
  };
  Object.defineProperty(instance, 'exports', { value: exports }); return instance;
} });
globalThis.postMessage = (message, ...args) => nativePost(message.type === 'reply' && message.id >= 990000 ? { ...message, result: { afterFree, releases } } : message, ...args);
`;
const orders = (n, prefix = []) => n ? ['post', 'close', 'late', 'again'].flatMap(action => orders(n - 1, [...prefix, action])) : [prefix];
async function check(browser, origin, profile) {
  const page = await browser.newPage();
  await page.route('**/worker.mjs', async route => {
    const response = await route.fetch();
    let source = await response.text();
    if (process.argv.includes('--unsafe-stop') && profile === 'development') source = source.replace('if ((true || true) && stopped) return;', '');
    if (process.argv.includes('--old-credit') && profile === 'development') source = source.replace('bridgeHistory = history; bridgeBusy = false;', 'bridgeHistory = history;');
    await route.fulfill({ response, body: instrument + source });
  });
  await page.addInitScript(() => {
    const Base = Worker;
    window.Worker = class extends Base {
      constructor(...args) { super(...args); window.worker = this; }
      terminate() {}
      end() { super.terminate(); }
      postMessage(message, ...args) {
        if (message.type === 'publishedAck' && window.insideRecord) window.earlyAck++;
        super.postMessage(message, ...args);
      }
    };
  });
  try {
    let schedules = 0;
    for (const order of [[], ...orders(1), ...orders(2), ...orders(3)]) {
      await page.goto(`${origin}/embed.html?held&names=1`);
      await page.evaluate(() => window.mounted.game.ready);
      const counted = await page.evaluate(async order => {
        const game = window.mounted.game, worker = window.worker;
        let id = 880000;
        for (const action of order) {
          if (action === 'post') game.post('add 1');
          else if (action === 'close' || action === 'again') game.close();
          else worker.postMessage({ type: 'input', id: ++id, kind: { name: 'Pressed', 0: 'move' } });
        }
        game.close();
        const counts = await new Promise(resolve => {
          const listener = e => { if (e.data.id === 990000) { worker.removeEventListener('message', listener); resolve(e.data.result); } };
          worker.addEventListener('message', listener); worker.postMessage({ type: 'barrier', id: 990000 });
        });
        worker.end(); return counts;
      }, order);
      assert.deepEqual(counted, { afterFree: 0, releases: 1 }, `${order}: no call follows session shutdown`);
      schedules++;
    }
    for (const query of ['names=0', 'names=0&large=1', 'names=0&wide=9007199254740992']) {
      await page.goto(`${origin}/embed.html?held&${query}`);
      assert.equal(await page.evaluate(() => window.mounted.game.ready), true);
      assert.deepEqual(await page.evaluate(() => window.mounted.records), [[{}, 1]], 'empty and refused snapshots deliver once');
      await page.evaluate(() => { window.mounted.game.close(); window.worker.end(); });
    }
    await page.goto(`${origin}/embed.html?held&names=1`); await page.evaluate(() => window.mounted.game.ready);
    const replacement = await page.evaluate(async () => {
      const worker = window.worker; let id = 900000;
      const raw = (type, fields = {}) => new Promise((resolve, reject) => {
        const own = ++id, listener = e => { if (e.data.id !== own) return; worker.removeEventListener('message', listener); e.data.error ? reject(Error(e.data.error)) : resolve(e.data.result); };
        worker.addEventListener('message', listener); worker.postMessage({ type, id: own, ...fields });
      });
      const save = await raw('save'), frames = [], raf = window.requestAnimationFrame;
      window.requestAnimationFrame = fn => frames.push(fn);
      window.mounted.game.post('add 1'); await raw('barrier'); await raw('advance', { n: 1 }); await raw('draw', { phase: 1 });
      await raw('load', { bytes: save }); await raw('barrier');
      frames.splice(0).forEach(fn => fn()); window.requestAnimationFrame = raf;
      const records = window.mounted.records; window.mounted.game.close(); worker.end(); return records;
    });
    assert.deepEqual(replacement.map(([r]) => r.count.count), [0, 0], 'load replaces a delayed old record before its frame');
    await page.goto(`${origin}/embed.html?held&names=0`); await page.evaluate(() => window.mounted.game.ready);
    const callback = await page.evaluate(async () => {
      const { mount } = await import('./embed.mjs'); window.worker.end();
      const canvas = document.createElement('canvas'); document.body.append(canvas);
      let game; window.earlyAck = 0;
      game = mount(canvas, { held: true, names: 1, onRecord() { window.insideRecord = true; game.close(); window.insideRecord = false; } });
      await game.ready; await new Promise(resolve => setTimeout(resolve, 0));
      window.worker.end(); return window.earlyAck;
    });
    assert.equal(callback, 0, 'close inside onRecord acknowledges after returning');
    return { schedules, callsAfterFree: 0, emptySnapshots: 3, staleRecords: 0 };
  } finally { await page.close(); }
}
await checkPage('host-count', { check, summary: results => ({ results }) });
