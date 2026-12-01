import { assertBunVersion } from '../../../../web/bun-pin.mjs';
assertBunVersion();
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { appendFileSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { loadavg, tmpdir } from 'node:os';
import { resolve, join, basename } from 'node:path';
import { chromium } from '../../../../../tools/browser/launch.mjs';
import { serve } from '../../../../web/build.mjs';
import { Steps } from '../../../../web/tests/steps.mjs';
import { perFrame } from './reading.mjs';
import code from './window.mjs' with { type: 'text' };

const [mode, output, left, right, n, repetitions = '5', which] = process.argv.slice(2);
assert(['counts', 'burst'].includes(mode) && output && left && right,
  'supply counts or burst, an unused output filename, and two built pages');
const frames = Number(n ?? (mode === 'counts' ? 600 : 120)), runs = Number(repetitions);
const cells = (which ?? (mode === 'counts' ? '2,5,8,11,1,4,3' : '2,5,8,11')).split(',').map(Number);
assert([frames, runs].every(v => Number.isInteger(v) && v > 0));
assert(cells.every(v => Number.isInteger(v) && v >= 0 && v < 12));
assert(mode !== 'burst' || cells.every(v => v % 3 === 2), 'burst needs moving-camera-only cells');
assert.notEqual(basename(left), basename(right), 'give the two page directories distinct names');
const selected = chromium({ needs: ['gpu'] });
assert(!selected.unavailable, selected.unavailable);
const dirs = [left, right].map(path => resolve(path));
const rows = dirs.map(dir => JSON.parse(readFileSync(join(dir, 'arguments.json'))));
const scratch = mkdtempSync(join(tmpdir(), 'frame-counters-'));
const counter = join(scratch, 'counters');
const inspect = ids => JSON.parse(execFileSync(counter, ids.map(String), { encoding: 'utf8' }));
const servers = [];
function content(dir, path) {
  if (path === '/favicon.ico') return new Response(null, { status: 204 });
  const headers = {
    'Cross-Origin-Opener-Policy': 'same-origin', 'Cross-Origin-Embedder-Policy': 'require-corp',
    'Content-Type': path.endsWith('.mjs') ? 'text/javascript' : path.endsWith('.wasm') ? 'application/wasm' : 'text/html'
  };
  if (path === '/processor-window.mjs') return new Response(code, { headers });
  if (path === '/worker.mjs') {
    const source = readFileSync(join(dir, path), 'utf8'), at = source.indexOf('    if (stationary) {');
    assert(at > 0, 'build a comparison worker with a stationary branch after device setup');
    const hook = "    const { measure } = await import('./processor-window.mjs');\n" +
      `    return await measure({ wasm, pointer, invoke, bound, raw, drain, decodeReplies, warm, frames, burst: ${mode === 'burst'} });\n`;
    return new Response(source.slice(0, at) + hook + source.slice(at), { headers });
  }
  return new Response(Bun.file(join(dir, path === '/' ? 'index.html' : path)), { headers });
}

async function target(browserCDP) {
  const { processInfo } = await browserCDP.send('SystemInfo.getProcessInfo');
  const renderers = processInfo.filter(p => p.type === 'renderer').map(p => p.id);
  const gpu = processInfo.filter(p => p.type === 'GPU').map(p => p.id);
  const sample = inspect(renderers);
  const workers = renderers.flatMap(pid => Object.keys(sample.usage[pid]?.threads ?? {})
    .filter(name => /DedicatedWorker/i.test(name)).map(thread => ({ pid, thread })));
  assert.equal(workers.length, 1, 'one renderer must own the comparison worker');
  assert.equal(gpu.length, 1, 'one GPU process must own the device');
  return { pids: [workers[0].pid, gpu[0]], thread: workers[0].thread, tb: sample.nsPerTick };
}

try {
  if (mode === 'counts') execFileSync('clang', ['-fobjc-arc', '-framework', 'Foundation', join(import.meta.dir, 'counters.m'), '-o', counter]);
  writeFileSync(output, '', { flag: 'wx' });
  for (const dir of dirs) servers.push(serve(0, dir, path => content(dir, path)));
  for (let run = 0; run < runs; run++) {
    const steps = new Steps();
    try {
      await steps.launch(selected.executable, 'processor');
      const cdp = await steps.browser.newBrowserCDPSession();
      for (let k = 0; k < cells.length; k++) {
        const cell = cells[(k + run) % cells.length];
        for (const index of (run % 2 ? [1, 0] : [0, 1])) {
          const page = await steps.browser.newPage();
          try {
            await page.goto('http://127.0.0.1:' + servers[index].port);
            const ready = await page.evaluate(({ args, frames }) => new Promise((resolve, reject) => {
              const worker = window.measureWorker = new Worker('./worker.mjs', { type: 'module' });
              worker.onmessage = ({ data }) => data.error ? reject(Error(data.error)) : resolve(data.ready);
              worker.onerror = event => reject(Error(event.message));
              const canvas = document.querySelector('canvas').transferControlToOffscreen();
              worker.postMessage({ canvas, args, warm: 30, frames }, [canvas]);
            }), { args: rows[index][cell], frames });
            assert(ready, 'worker did not finish warmup');
            const sample = { run, cell, variant: basename(dirs[index]), load: [loadavg()[0]] };
            if (mode === 'counts') Object.assign(sample, await target(cdp));
            for (const op of (mode === 'counts' ? ['draw', 'rest'] : ['burst'])) {
              const begin = sample.pids && inspect(sample.pids).usage;
              const result = await page.evaluate(command => new Promise((resolve, reject) => {
                window.measureWorker.onmessage = ({ data }) => data.error ? reject(Error(data.error)) : resolve(data);
                window.measureWorker.postMessage(command);
              }), { mode: op, ms: sample.draw?.ms });
              const end = sample.pids && inspect(sample.pids).usage;
              assert(result.mode === op && result.count > 0);
              sample[op] = { ...result, begin, end };
              sample.load.push(loadavg()[0]);
            }
            if (mode === 'counts') sample.perFrame = perFrame(sample);
            appendFileSync(output, JSON.stringify(sample) + '\n');
            console.log(JSON.stringify({ run, cell, page: sample.variant, load: sample.load, perFrame: sample.perFrame }));
          } finally { await page.close(); }
        }
      }
    } finally { if (steps.child) await steps.close('processor'); }
  }
} finally {
  for (const server of servers) server.stop(true);
  rmSync(scratch, { recursive: true, force: true });
}
