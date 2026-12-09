import { describe, expect, mock, test } from 'bun:test';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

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
    attachHeightDrag: () => {},
    attachSwipe: () => {
      throw new Error('legacy attachSwipe fallback must not run when motion.wasm exports m_gp_register_swipe');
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
  const built = Bun.spawnSync(
    ['cargo', 'rustc', '--target', 'wasm32-unknown-unknown', '--lib', '-p', 'exact-web-js-motion', '--crate-type', 'cdylib',
      '--message-format=json-render-diagnostics'],
    { cwd: repoRoot, stdout: 'pipe', stderr: 'inherit' },
  );
  if (built.exitCode !== 0) {
    throw new Error(`failed to build exact-web-js-motion cdylib wasm (exit ${built.exitCode})`);
  }
  // The module Cargo reports for this build, never a product another build left behind.
  const wasmPath = built.stdout.toString().split('\n')
    .flatMap(line => { try { return [JSON.parse(line)]; } catch { return []; } })
    .filter(row => row.reason === 'compiler-artifact' && row.target?.name === 'exact_web_js_motion')
    .flatMap(row => row.filenames).find(file => file.endsWith('.wasm'));
  if (!wasmPath) throw new Error('Cargo reported no exact-web-js-motion wasm module');
  return new Uint8Array(readFileSync(wasmPath));
}

function makeFakeElement(id) {
  return {
    id,
    style: { cssText: '', touchAction: 'auto', translate: '0px 0px' },
    isConnected: true,
    listeners: new Map(),
    addEventListener(t, fn) { this.listeners.set(t, fn); },
    removeEventListener(t, fn) { if (this.listeners.get(t) === fn) this.listeners.delete(t); },
    dispatch(e) { this.listeners.get(e.type)?.(e); },
  };
}

describe('Real motion.wasm + host/web-js/motion.js GestureProgram E2E (LLP 1215.001 / 1215.002)', () => {
  test('executes real Rust WASM detent sheet + haptic + spring lowering and swipe migration with zero WASM mocks', async () => {
    const wasmBytes = loadRealMotionWasm();
    animateOps.length = 0;

    const sheet = makeFakeElement('sheet-7');
    const card = makeFakeElement('card-8');
    const views = new Map([
      [7, sheet],
      [8, card],
    ]);
    const idMap = new Map([
      [sheet, 7],
      [card, 8],
    ]);

    let translateWhenSpringAnimated = null;
    const origPush = animateOps.push.bind(animateOps);
    animateOps.push = op => {
      if (op.id === 7 && op.values && op.values.length > 0) {
        translateWhenSpringAnimated = sheet.style.translate;
      }
      return origPush(op);
    };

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

      // 1. Seed observed slot + transition via real m_transitions / m_observe.
      mo.observe(7, ['0px 0px', 1, 0, 1, 'translate -exact-spring(180, 12, 1)', null]);
      mo.flush();

      // 2. Register real Contract gesture DSL via real m_gp_register_dsl!
      const lifecycle = [];
      const haptics = [];
      const presents = [];
      const detentCommits = [];
      sheet.$detentrelease = (target, velocity) => detentCommits.push([target, velocity]);
      const detach = mo.gesture(sheet, 'detents(translate, 0, 300, 600, resistance=0.2)', {
        onEvent: ev => lifecycle.push(ev),
        onHaptic: ev => haptics.push(ev),
        onPresent: ev => presents.push(ev),
      });
      expect(typeof detach).toBe('function');
      // Idempotent re-registration with identical DSL returns the same detacher.
      expect(mo.gesture(sheet, 'detents(translate, 0, 300, 600, resistance=0.2)')).toBe(detach);
      // Real Rust TouchAction bitmask for vertical pan + scroll=lock:
      expect(sheet.style.touchAction).toBe('pan-x pinch-zoom');

      // 3. Drive real pointer stream: Down(0) -> Move(16, begins) -> Move(330, crosses 300 detent) -> Up(330)
      nowMs = 0;
      sheet.dispatch({ type: 'pointerdown', pointerId: 1, clientX: 50, clientY: 0, timeStamp: 0 });
      nowMs = 10;
      sheet.dispatch({ type: 'pointermove', pointerId: 1, clientX: 50, clientY: 16, timeStamp: 10 });
      nowMs = 40;
      sheet.dispatch({ type: 'pointermove', pointerId: 1, clientX: 50, clientY: 330, timeStamp: 40 });

      expect(lifecycle.some(e => e.kind === 'began')).toBe(true);
      expect(presents.length).toBeGreaterThanOrEqual(2);
      expect(sheet.style.translate).not.toBe('0px 0px');
      // Crossing detent 300 emitted a real Rust Selection haptic cue!
      expect(haptics.length).toBe(1);
      expect(haptics[0].kind).toBe('selection');

      nowMs = 60;
      sheet.dispatch({ type: 'pointerup', pointerId: 1, clientX: 50, clientY: 330, timeStamp: 60 });

      const ended = lifecycle.find(e => e.kind === 'ended');
      expect(ended).toBeDefined();
      expect(ended.committedTarget).toBeDefined();
      // High downward velocity projects cleanly onto the 600px detent!
      expect(ended.committedTarget[1]).toBe(600);
      // Real Rust TAG_COMMIT invoked sheet.$detentrelease(target, velocity)!
      expect(detentCommits.length).toBe(1);
      expect(detentCommits[0][0]).toBe(600);
      expect(Number.isFinite(detentCommits[0][1])).toBe(true);
      expect(detentCommits[0][1]).toBeGreaterThan(0);
      // Committed inline translate was written BEFORE real Rust m_lower animated the spring!
      expect(sheet.style.translate).toBe('0px 600px');
      expect(translateWhenSpringAnimated).toBe('0px 600px');
      const springOp = animateOps.find(op => op.id === 7 && op.property === 'translate' && op.values.length > 2);
      expect(springOp).toBeDefined();
      expect(springOp.duration).toBeGreaterThan(0);

      // 4. Real motion.wasm swipe migration (m_gp_register_swipe, zero legacy fallback!).
      let swipedRight = 0;
      card.$swipe = () => { swipedRight += 1; };
      mo.observe(8, ['0px 0px', 1, 0, 1, 'translate -exact-spring(180, 12, 1)', null]);
      mo.flush();
      mo.swipe(card);
      expect(card.style.touchAction).toBe('pan-y pinch-zoom');
      // 4a. Starting inside the 20px leading edge inset (clientX=10) yields to system back!
      nowMs = 100;
      card.dispatch({ type: 'pointerdown', pointerId: 2, clientX: 10, clientY: 50, timeStamp: 100 });
      nowMs = 115;
      card.dispatch({ type: 'pointermove', pointerId: 2, clientX: 25, clientY: 50, timeStamp: 115 });
      nowMs = 130;
      card.dispatch({ type: 'pointermove', pointerId: 2, clientX: 140, clientY: 50, timeStamp: 130 });
      nowMs = 145;
      card.dispatch({ type: 'pointerup', pointerId: 2, clientX: 140, clientY: 50, timeStamp: 145 });
      expect(swipedRight).toBe(0);
      // 4b. Starting past the 20px leading edge inset (clientX=40) recognizes & fires swipe!
      nowMs = 200;
      card.dispatch({ type: 'pointerdown', pointerId: 3, clientX: 40, clientY: 50, timeStamp: 200 });
      nowMs = 215;
      card.dispatch({ type: 'pointermove', pointerId: 3, clientX: 55, clientY: 50, timeStamp: 215 });
      nowMs = 230;
      card.dispatch({ type: 'pointermove', pointerId: 3, clientX: 170, clientY: 50, timeStamp: 230 });
      nowMs = 245;
      card.dispatch({ type: 'pointerup', pointerId: 3, clientX: 170, clientY: 50, timeStamp: 245 });
      expect(swipedRight).toBe(1);

      // 4c. Disabled card refuses commit dispatch (P13 guard).
      card.closest = sel => (sel === '[disabled]' ? card : null);
      nowMs = 300;
      card.dispatch({ type: 'pointerdown', pointerId: 4, clientX: 40, clientY: 50, timeStamp: 300 });
      nowMs = 315;
      card.dispatch({ type: 'pointermove', pointerId: 4, clientX: 55, clientY: 50, timeStamp: 315 });
      nowMs = 330;
      card.dispatch({ type: 'pointermove', pointerId: 4, clientX: 170, clientY: 50, timeStamp: 330 });
      nowMs = 345;
      card.dispatch({ type: 'pointerup', pointerId: 4, clientX: 170, clientY: 50, timeStamp: 345 });
      expect(swipedRight).toBe(1);
      card.closest = undefined;

      // 5. Unmount cleanup restores touchAction and detaches listeners cleanly.
      mo.gone(7);
      expect(sheet.style.touchAction).toBe('auto');
      expect(sheet.listeners.size).toBe(0);
      mo.gone(8);
      expect(card.style.touchAction).toBe('auto');
      expect(card.listeners.size).toBe(0);
    } finally {
      globalThis.__files = prevFiles;
      globalThis.exact = prevExact;
    }
  });
});
