import { beforeAll, describe, expect, test } from 'bun:test';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { engine, mountMotion } from '../src/motion-runtime.js';
import { webPublisher } from './support/browser.mjs';

const publisher = webPublisher();
let html, wasmBytes;

beforeAll(() => {
  const repoRoot = resolve(import.meta.dir, '../..');
  const outDir = mkdtempSync(join(tmpdir(), 'exact-apple-gestures-static-web-'));
  const distDir = join(outDir, 'dist');
  try {
    const build = Bun.spawnSync(
      [publisher, '--static-web', 'build', 'apps/apple-gestures', '--out', distDir, '--json'],
      { cwd: repoRoot, stdout: 'pipe', stderr: 'pipe' },
    );
    expect(build.exitCode, build.stdout.toString() + build.stderr.toString()).toBe(0);
    const envelope = JSON.parse(build.stdout.toString());
    expect(envelope.verdict).toBe('pass');
    expect(existsSync(join(distDir, 'exact-motion.mjs'))).toBe(true);
    wasmBytes = readFileSync(join(distDir, 'motion.wasm'));
    html = readFileSync(join(distDir, 'index.html'), 'utf8');
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
}, 60_000);

function makeFakeElement(id) {
  return {
    id,
    style: { cssText: '', touchAction: 'auto', translate: '0px 0px', height: '64px' },
    isConnected: true,
    listeners: new Map(),
    addEventListener(t, fn) { this.listeners.set(t, fn); },
    removeEventListener(t, fn) { if (this.listeners.get(t) === fn) this.listeners.delete(t); },
    dispatch(e) { this.listeners.get(e.type)?.(e); },
  };
}

describe('apps/apple-gestures on exact-static-web + exact-web-motion (LLP 1215.003, LLP 1241 D4)', () => {
  test('builds apps/apple-gestures via exact --static-web build and drives all 5 gesture programs through unmocked motion.wasm', async () => {
    expect(html).toContain('swipe(both, knee=64, commit=110, resistance=0.2)');
    expect(html).toContain('photo-transform(min-scale=0.6, max-scale=3.0); tap(taps=2); simultaneous(0, 1)');
    expect(html).toContain('long-press(duration=0.35); pan; sequence(0, 1)');
    expect(html).toContain('height-drag(min=64, max=124, detents=64 124)');
    expect(html).toContain('detents(translate, -220, -110, 0, resistance=0.2, scroll=handoff)');
    expect(html).toContain('single-list');
    expect(html).toContain('col-todo');
    expect(html).toContain('col-done');
    expect(html).toContain('board');

    const animateOps = [];
    const swipeCard = makeFakeElement('swipe-card');
    const photoCard = makeFakeElement('photo-card');
    const holdCard = makeFakeElement('hold-drag-card');
    const drawer = makeFakeElement('height-drawer');
    const sheet = makeFakeElement('detent-sheet');
    const views = new Map([[1, swipeCard], [2, photoCard], [3, drawer], [4, sheet], [5, holdCard]]);
    const idMap = new Map([[swipeCard, 1], [photoCard, 2], [drawer, 3], [sheet, 4], [holdCard, 5]]);

    const prevFiles = globalThis.__files;
    globalThis.__files = (name) => (name === 'motion.wasm' ? wasmBytes : null);
    let mo;
    try {
      let nowMs = 0;
      mo = await engine({
        clock: { agent: true, get now() { return nowMs; } },
        wall: () => nowMs,
        views,
        viewId: (el) => idMap.get(el),
        controller: { animate: (op) => animateOps.push(op), retire: () => {}, destroy: () => {} },
        say: (msg) => { throw new Error(`unexpected motion error: ${msg}`); },
      });

      const commits = { swipeRight: 0, photo: 0, dblclick: 0, longpress: 0, panrelease: 0, height: [], detent: [] };
      swipeCard.$swipe = () => { commits.swipeRight += 1; };
      photoCard.$trelease = (x, y, s) => { commits.photo += 1; expect(Number.isFinite(x + y + s)).toBe(true); };
      photoCard.$dblclick = () => { commits.dblclick += 1; };
      holdCard.$longpress = () => { commits.longpress += 1; };
      holdCard.$panrelease = (vx, vy) => { commits.panrelease += 1; expect(Number.isFinite(vx + vy)).toBe(true); };
      drawer.$heightrelease = (h, v) => { commits.height.push([h, v]); };
      sheet.$detentrelease = (t, v) => { commits.detent.push([t, v]); };

      mo.observe(1, ['0px 0px', 1, 0, 1, 'translate -exact-spring(180, 12, 1)', null]);
      mo.observe(2, ['0px 0px', 1, 0, 1, 'translate -exact-spring(180, 12, 1)', null]);
      mo.observe(3, ['0px 0px', 1, 0, 1, 'height -exact-spring(180, 12, 1)', null]);
      mo.observe(4, ['0px 0px', 1, 0, 1, 'translate -exact-spring(180, 12, 1)', null]);
      mo.observe(5, ['0px 0px', 1, 0, 1, 'translate -exact-spring(180, 12, 1)', null]);
      mo.height(3, [64, null]);
      mo.flush();

      mo.gesture(swipeCard, 'swipe(both, knee=64, commit=110, resistance=0.2)');
      mo.gesture(photoCard, 'photo-transform(min-scale=0.6, max-scale=3.0); tap(taps=2); simultaneous(0, 1)');
      mo.gesture(holdCard, 'long-press(duration=0.35); pan; sequence(0, 1)');
      mo.gesture(drawer, 'height-drag(min=64, max=124, detents=64 124)');
      mo.gesture(sheet, 'detents(translate, -220, -110, 0, resistance=0.2, scroll=handoff)');

      const drag = (el, pid, x0, y0, x1, y1, t0) => {
        nowMs = t0;
        el.dispatch({ type: 'pointerdown', pointerId: pid, clientX: x0, clientY: y0, isPrimary: true, button: 0, timeStamp: t0 });
        nowMs = t0 + 40;
        el.dispatch({ type: 'pointermove', pointerId: pid, clientX: (x0 + x1) / 2, clientY: (y0 + y1) / 2, isPrimary: true, timeStamp: t0 + 40 });
        nowMs = t0 + 80;
        el.dispatch({ type: 'pointermove', pointerId: pid, clientX: x1, clientY: y1, isPrimary: true, timeStamp: t0 + 80 });
        nowMs = t0 + 100;
        el.dispatch({ type: 'pointerup', pointerId: pid, clientX: x1, clientY: y1, isPrimary: true, timeStamp: t0 + 100 });
      };

      drag(swipeCard, 1, 40, 40, 200, 40, 100);
      expect(commits.swipeRight).toBe(1);

      drag(photoCard, 2, 100, 100, 190, 120, 300);
      expect(commits.photo).toBe(1);
      nowMs = 450;
      photoCard.dispatch({ type: 'pointerdown', pointerId: 10, clientX: 100, clientY: 100, isPrimary: true, button: 0, timeStamp: 450 });
      nowMs = 470;
      photoCard.dispatch({ type: 'pointerup', pointerId: 10, clientX: 100, clientY: 100, isPrimary: true, timeStamp: 470 });
      nowMs = 520;
      photoCard.dispatch({ type: 'pointerdown', pointerId: 11, clientX: 101, clientY: 100, isPrimary: true, button: 0, timeStamp: 520 });
      nowMs = 540;
      photoCard.dispatch({ type: 'pointerup', pointerId: 11, clientX: 101, clientY: 100, isPrimary: true, timeStamp: 540 });
      expect(commits.dblclick).toBe(1);

      nowMs = 600;
      holdCard.dispatch({ type: 'pointerdown', pointerId: 12, clientX: 40, clientY: 40, isPrimary: true, button: 0, timeStamp: 600 });
      await new Promise((r) => setTimeout(r, 380));
      expect(commits.longpress).toBe(1);
      nowMs = 1000;
      holdCard.dispatch({ type: 'pointermove', pointerId: 12, clientX: 120, clientY: 40, isPrimary: true, timeStamp: 1000 });
      nowMs = 1040;
      holdCard.dispatch({ type: 'pointerup', pointerId: 12, clientX: 160, clientY: 40, isPrimary: true, timeStamp: 1040 });
      expect(commits.panrelease).toBe(1);

      drag(drawer, 3, 100, 200, 100, 120, 1200);
      expect(commits.height.length).toBe(1);
      expect(commits.height[0][0]).toBeCloseTo(124, 0);

      drag(sheet, 4, 100, 400, 100, 150, 1400);
      expect(commits.detent.length).toBe(1);
      expect(commits.detent[0][0]).toBeCloseTo(-220, 0);
    } finally {
      mo?.close?.();
      globalThis.__files = prevFiles;
    }
  }, 60_000);
});

test('a photo handle without ResizeObserver reports its clip before its photo and detaches on close', async () => {
  const previous = globalThis.__files;
  const clip = {clientWidth: 300, clientHeight: 200, getAttribute: () => null};
  const photo = Object.assign(makeFakeElement('photo'), {
    getAttribute: () => null, parentElement: clip, offsetWidth: 420, offsetHeight: 280,
    getBoundingClientRect: () => ({left: 0, top: 0, width: 420, height: 280}),
  });
  const sizes = [];
  const handle = Object.assign(makeFakeElement('handle'), {
    parentElement: photo,
    getAttribute: k => k === 'data-transformdragfor' ? 'photo' : null,
    $tgeometry: (...size) => sizes.push(size),
  });
  let mounted;
  try {
    globalThis.__files = name => name === 'motion.wasm' ? wasmBytes : null;
    mounted = await mountMotion({querySelectorAll: () => [handle]});
    mounted.sync();
    expect(sizes).toEqual([[300, 200, 420, 280]]);
  } finally {
    mounted?.close();
    globalThis.__files = previous;
  }
  expect(handle.listeners.size).toBe(0);
});
