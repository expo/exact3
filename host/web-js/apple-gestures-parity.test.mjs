import { describe, expect, mock, test } from 'bun:test';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const animateOps = [];
mock.module('./navigation.js', () => ({ inertAncestor: () => false }));
mock.module('./motion-glue.js', () => ({
  motionController: () => ({
    animate: op => animateOps.push(op),
    retire: () => {},
    style: () => {},
    commit: () => {},
    followTimelines: () => {},
    heightBinding: () => {},
    attachHeightDrag: () => {
      throw new Error('legacy attachHeightDrag fallback must not run when gesture="..." is active');
    },
    attachSwipe: () => {
      throw new Error('legacy attachSwipe fallback must not run when gesture="..." is active');
    },
    destroy: () => {},
  }),
}));
mock.module('./transform.js', () => ({
  transformDrags: () => ({
    request: () => ({ accepted: false }),
    reconcile: () => [],
    attach: () => {},
    ended: () => {},
    gone: () => {},
  }),
}));
mock.module('./arrange.js', () => ({
  arrangeDrags: () => ({
    controller: { state: () => {} },
    request: () => ({ accepted: false }),
    before: () => {},
    reconcile: () => {},
    handle: () => {},
    gone: () => {},
  }),
}));
mock.module('./drag-target.js', () => ({ dragTarget: () => null }));

const { engine } = await import('./motion.js');

function loadRealMotionWasm() {
  const repoRoot = resolve(import.meta.dir, '../..');
  const cargoTarget = process.env.CARGO_TARGET_DIR || resolve(repoRoot, 'target');
  const triple = 'wasm32-unknown-unknown';
  const wasmFile = 'exact_web_js_motion.wasm';
  const debugPath = join(cargoTarget, triple, 'debug', wasmFile);
  const releasePath = join(cargoTarget, triple, 'release', wasmFile);
  if (!existsSync(debugPath) && !existsSync(releasePath)) {
    const built = Bun.spawnSync(
      ['cargo', 'rustc', '--target', triple, '--lib', '-p', 'exact-web-js-motion', '--crate-type', 'cdylib'],
      { cwd: repoRoot, stdout: 'inherit', stderr: 'inherit' },
    );
    if (built.exitCode !== 0) {
      throw new Error(`failed to build exact-web-js-motion cdylib wasm (exit ${built.exitCode})`);
    }
  }
  return new Uint8Array(readFileSync(existsSync(debugPath) ? debugPath : releasePath));
}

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

describe('apps/apple-gestures Web-JS parity against iOS Simulator XCUITest (LLP 1215.003)', () => {
  test('emits zero-warning Web bundle with all 4 gesture programs and commits via unmocked motion.wasm', async () => {
    const repoRoot = resolve(import.meta.dir, '../..');
    const appPath = resolve(repoRoot, 'apps/apple-gestures/app.contract');
    const outDir = mkdtempSync(join(tmpdir(), 'exact-apple-gestures-web-'));
    try {
      const build = Bun.spawnSync(
        ['cargo', 'run', '-p', 'exact-web-js', '--', 'js', appPath, '-o', outDir],
        { cwd: repoRoot, stdout: 'pipe', stderr: 'pipe' },
      );
      const output = `${build.stdout.toString()}\n${build.stderr.toString()}`;
      expect(build.exitCode).toBe(0);
      expect(output).not.toContain('warning [');
      const js = readFileSync(join(outDir, 'app.js'), 'utf8');
      expect(js).toContain('onGesture');
      expect(js).toContain('onSwipe');
      expect(js).toContain('onSwipeLeft');
      expect(js).toContain('onTRelease');
      expect(js).toContain('onHeight');
      expect(js).toContain('onDetentRelease');
      expect(js).toContain('onLongPress');
      expect(js).toContain('onPanRelease');
      expect(js).toContain('swipe(both, knee=64, commit=110, resistance=0.2)');
      expect(js).toContain('photo-transform(min-scale=0.6, max-scale=3.0); tap(taps=2); simultaneous(0, 1)');
      expect(js).toContain('long-press(duration=0.35); pan; sequence(0, 1)');
      expect(js).toContain('height-drag(min=64, max=124, detents=64 124)');
      expect(js).toContain('detents(translate, -220, -110, 0, resistance=0.2, scroll=handoff)');
      expect(js).toContain('single-list');
      expect(js).toContain('col-todo');
      expect(js).toContain('col-done');
      expect(js).toContain('board');
    } finally {
      rmSync(outDir, { recursive: true, force: true });
    }

    // Drive the exact 4 gesture specs from apps/apple-gestures through unmocked motion.wasm!
    const wasmBytes = loadRealMotionWasm();
    animateOps.length = 0;
    const swipeCard = makeFakeElement('swipe-card');
    const photoCard = makeFakeElement('photo-card');
    const holdCard = makeFakeElement('hold-drag-card');
    const drawer = makeFakeElement('height-drawer');
    const sheet = makeFakeElement('detent-sheet');
    const views = new Map([[1, swipeCard], [2, photoCard], [3, drawer], [4, sheet], [5, holdCard]]);
    const idMap = new Map([[swipeCard, 1], [photoCard, 2], [drawer, 3], [sheet, 4], [holdCard, 5]]);

    const prevFiles = globalThis.__files;
    const prevExact = globalThis.exact;
    globalThis.__files = name => (name === 'motion.wasm' ? wasmBytes : null);
    globalThis.exact = { After: [] };
    let mo;
    try {
      let nowMs = 0;
      mo = await engine({
        clock: { agent: true, get now() { return nowMs; } },
        wall: () => nowMs,
        views,
        viewId: el => idMap.get(el),
        hooks: {},
        say: msg => { throw new Error(`unexpected motion error: ${msg}`); },
        inflight: { n: 0 },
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

      // 1. Swipe card right past 64px knee
      drag(swipeCard, 1, 40, 40, 200, 40, 100);
      expect(commits.swipeRight).toBe(1);

      // 2. Photo card pan -> transformrelease, then double-tap -> dblclick!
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

      // 3. Hold + Drag (sequence(long-press, pan)) -> real timer fires longpress, move+up fires panrelease!
      nowMs = 600;
      holdCard.dispatch({ type: 'pointerdown', pointerId: 12, clientX: 40, clientY: 40, isPrimary: true, button: 0, timeStamp: 600 });
      await new Promise(r => setTimeout(r, 380));
      expect(commits.longpress).toBe(1);
      nowMs = 1000;
      holdCard.dispatch({ type: 'pointermove', pointerId: 12, clientX: 120, clientY: 40, isPrimary: true, timeStamp: 1000 });
      nowMs = 1040;
      holdCard.dispatch({ type: 'pointerup', pointerId: 12, clientX: 160, clientY: 40, isPrimary: true, timeStamp: 1040 });
      expect(commits.panrelease).toBe(1);

      // 4. Height drawer drag up -> heightrelease(124)
      drag(drawer, 3, 100, 200, 100, 120, 1200);
      expect(commits.height.length).toBe(1);
      expect(commits.height[0][0]).toBeCloseTo(124, 0);

      // 5. Detent sheet drag up -> detentrelease(-220)
      drag(sheet, 4, 100, 400, 100, 150, 1400);
      expect(commits.detent.length).toBe(1);
      expect(commits.detent[0][0]).toBeCloseTo(-220, 0);
    } finally {
      mo?.close?.();
      globalThis.__files = prevFiles;
      globalThis.exact = prevExact;
    }
  });
});
