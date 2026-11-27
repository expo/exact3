import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { chromium } from '../../../tools/browser/launch.mjs';
import { serve } from '../../../game/web/build.mjs';
import { Steps } from '../../../game/web/tests/steps.mjs';
import { nativeOnlyFrames } from './native-only-frames.mjs';

// Run after both GPU web profiles and the ring have been built.
const rows = (await readFile(new URL('wire-bounds.hex', import.meta.url), 'utf8')).trim().split('\n').map(row => row.split(' '));
const steps = new Steps('');
const server = serve(0, process.cwd(), async path => {
  if (path === '/') return new Response('<!doctype html><canvas width="1" height="1"></canvas>', { headers: { 'Content-Type': 'text/html' } });
  if (path.endsWith('.js')) return new Response(Bun.file(`.${path}`), { headers: { 'Content-Type': 'text/javascript' } });
});
try {
  const selected = chromium({ needs: ['gpu'] });
  assert(!selected.unavailable, selected.unavailable);
  const browser = await steps.launch(selected.executable, 'wire');
  const page = await browser.newPage();
  await page.goto(`http://127.0.0.1:${server.port}`);
  const counts = await steps.group('wire.bounds', () => page.evaluate(async ({ rows, native }) => {
    const { decodeReplies } = await import('/gpu/web/shared/replies.mjs');
    const { RingDevice, testAccess, hash } = await import('/gpu/ring/dist/tests/ring-test.mjs');
    const check = (ok, message) => { if (!ok) throw Error(message); };
    const drain = async device => {
      const replies = [];
      for (let i = 0; i < 600; i++) {
        replies.push(...decodeReplies(device.poll()));
        if (!device.pending()) return replies;
        await new Promise(requestAnimationFrame);
      }
      throw Error('submission did not drain');
    };
    const counts = {};
    for (const mode of ['wasm', 'wasm-check', 'bytes', 'encoded', 'live']) {
      let module;
      if (mode.startsWith('wasm')) {
        module = await import(`/gpu/web/dist/${mode === 'wasm-check' ? 'check/' : ''}exact_gpu_web.js`);
        await module.default();
      }
      counts[mode] = 0;
      for (const [name, expected, hex] of rows) {
        // Positive controls must also satisfy the platform's binding alignment and size rules.
        if (expected === 'accept' && !['empty', 'Uniform-limit', 'StorageRead-limit', 'read-0', 'surface-0'].includes(name)) continue;
        const canvas = document.querySelector('canvas');
        const device = module ? await module.WebDevice.make(canvas) : new RingDevice(await (await navigator.gpu.requestAdapter()).requestDevice());
        try {
          if (!module) await device.attach(0, canvas);
          const bytes = Uint8Array.from(hex.match(/../g), h => parseInt(h, 16));
          if (mode === 'encoded' || mode === 'live') {
            if (mode === 'live') {
              const view = new DataView(bytes.buffer);
              view.setUint32(4, view.getUint32(4, true) + 0x80000000, true);
              view.setBigUint64(bytes.length - 8, hash(bytes.subarray(0, -8)), true);
            }
            const token = {};
            testAccess(device).encoded.set(token, { bytes, arenaLength: 0, staging: true });
            device.submit_encoded(7n, token);
          } else device.submit(7n, bytes);
          const replies = await drain(device), terminals = replies.filter(r => ['Committed', 'Refused', 'Fault'].includes(r.body.name));
          check(terminals.length === 1 && terminals[0].submission === 7n, `${mode}/${name}: exactly one unchanged terminal`);
          check((terminals[0].body.name === 'Committed') === (expected === 'accept'), `${mode}/${name}: ${JSON.stringify(terminals[0].body)}`);
          if (expected !== 'accept') check((terminals[0].body.refusal?.reason ?? terminals[0].body.reason).includes('fix:'), `${mode}/${name}: actionable refusal`);
          counts[mode]++;
        } finally { device.free(); }
      }
    }
    for (const [mode, folder] of [['ring-release', ''], ['ring-development', 'development/']]) {
      const { RingDevice: PublishedRing } = await import(`/gpu/ring/dist/${folder}ring.mjs`);
      counts[mode] = 0;
      for (const [name, bytes, baseline] of native) {
        const adapter = await navigator.gpu.requestAdapter();
        check(adapter, 'native-tag preflight needs a real WebGPU adapter');
        let calls = 0;
        const tracked = raw => new Proxy(raw, {
          get(target, key) {
            const value = Reflect.get(target, key, target);
            if (key === 'queue') return tracked(value);
            if (typeof value !== 'function') return value;
            return (...args) => {
              if (key !== 'destroy') calls++;
              return Reflect.apply(value, target, args);
            };
          },
        });
        const device = new PublishedRing(tracked(await adapter.requestDevice()));
        try {
          device.submit_bytes(7n, Uint8Array.from(bytes));
          const [reply, ...rest] = await drain(device);
          check(!rest.length && reply?.body.name === 'Refused', `${name}: decode refusal`);
          check(reply.body.refusal.reason.includes('unknown wire tag'), `${name}: unknown wire tag`);
          check(calls === 0, `${name}: ${calls} native GPU calls before refusal`);
          counts[mode]++;
        } finally { device.free(); }
        const controlAdapter = await navigator.gpu.requestAdapter();
        check(controlAdapter, 'positive control needs a fresh WebGPU adapter');
        const control = new PublishedRing(await controlAdapter.requestDevice());
        try {
          control.submit_bytes(8n, Uint8Array.from(baseline));
          const replies = await drain(control);
          const terminal = replies.filter(r => ['Committed', 'Refused', 'Fault'].includes(r.body.name));
          check(terminal.length === 1 && terminal[0].submission === 8n && terminal[0].body.name === 'Committed',
            `${mode}/${name}: positive control was not committed`);
        } finally { control.free(); }
      }
    }
    return counts;
  }, { rows, native: nativeOnlyFrames().map(([name, bytes, baseline]) => [name, [...bytes], [...baseline]]) }));
  console.log(JSON.stringify({ status: 'PASS', counts }));
} finally {
  await steps.close('wire');
  server.stop(true);
}
