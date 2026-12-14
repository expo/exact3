import { describe, expect, test } from 'bun:test';
import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { engine } from '../src/motion-runtime.js';

function loadRealMotionWasm() {
  const repoRoot = resolve(import.meta.dir, '../..');
  const target = process.env.CARGO_TARGET_DIR || resolve(repoRoot, 'target');
  const prebuilt = resolve(target, 'wasm32-unknown-unknown/release/exact_web_motion.wasm');
  if (existsSync(prebuilt)) {
    return new Uint8Array(readFileSync(prebuilt));
  }
  const built = Bun.spawnSync(
    ['cargo', 'rustc', '--release', '--target', 'wasm32-unknown-unknown', '--lib', '-p', 'exact-web-motion', '--crate-type', 'cdylib',
      '--message-format=json-render-diagnostics'],
    { cwd: repoRoot, stdout: 'pipe', stderr: 'inherit' },
  );
  if (built.exitCode !== 0) {
    throw new Error(`failed to build exact-web-motion cdylib wasm (exit ${built.exitCode})`);
  }
  const wasmPath = built.stdout.toString().split('\n')
    .flatMap((line) => { try { return [JSON.parse(line)]; } catch { return []; } })
    .filter((row) => row.reason === 'compiler-artifact' && row.target?.name === 'exact_web_motion')
    .flatMap((row) => row.filenames).find((file) => file.endsWith('.wasm'));
  if (!wasmPath) throw new Error('Cargo reported no exact-web-motion wasm module');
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

describe('Real exact-web-motion WASM + web/src/motion-runtime.js E2E (LLP 1215.001 / 1215.002 / 1241 D4)', () => {
  test('executes real Rust WASM detent sheet, haptic, spring lowering, swipe, and visibility wiring', async () => {
    const wasmBytes = loadRealMotionWasm();
    const animateOps = [];
    const sheet = makeFakeElement('sheet-7');
    const card = makeFakeElement('card-8');
    const views = new Map([[7, sheet], [8, card]]);
    const idMap = new Map([[sheet, 7], [card, 8]]);

    let translateWhenSpringAnimated = null;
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
        controller: {
          animate: (op) => {
            if (op.id === 7 && op.values && op.values.length > 0) {
              translateWhenSpringAnimated = sheet.style.translate;
            }
            animateOps.push(op);
          },
          retire: () => {},
          destroy: () => {},
        },
        say: (msg) => { throw new Error(`unexpected motion error: ${msg}`); },
      });

      mo.observe(7, ['0px 0px', 1, 0, 1, 'translate -exact-spring(180, 12, 1)', null]);
      mo.flush();

      const lifecycle = [];
      const haptics = [];
      const presents = [];
      const detentCommits = [];
      sheet.$detentrelease = (target, velocity) => detentCommits.push([target, velocity]);
      const detach = mo.gesture(sheet, 'detents(translate, 0, 300, 600, resistance=0.2)', {
        onEvent: (ev) => lifecycle.push(ev),
        onHaptic: (ev) => haptics.push(ev),
        onPresent: (ev) => presents.push(ev),
      });
      expect(typeof detach).toBe('function');
      expect(mo.gesture(sheet, 'detents(translate, 0, 300, 600, resistance=0.2)')).toBe(detach);
      expect(sheet.style.touchAction).toBe('pan-x pinch-zoom');

      nowMs = 0;
      sheet.dispatch({ type: 'pointerdown', pointerId: 1, clientX: 50, clientY: 0, timeStamp: 0 });
      nowMs = 10;
      sheet.dispatch({ type: 'pointermove', pointerId: 1, clientX: 50, clientY: 16, timeStamp: 10 });
      nowMs = 40;
      sheet.dispatch({ type: 'pointermove', pointerId: 1, clientX: 50, clientY: 330, timeStamp: 40 });

      expect(lifecycle.some((e) => e.kind === 'began')).toBe(true);
      expect(presents.length).toBeGreaterThanOrEqual(2);
      expect(sheet.style.translate).not.toBe('0px 0px');
      expect(haptics.length).toBe(1);
      expect(haptics[0].kind).toBe('selection');

      nowMs = 60;
      sheet.dispatch({ type: 'pointerup', pointerId: 1, clientX: 50, clientY: 330, timeStamp: 60 });

      const ended = lifecycle.find((e) => e.kind === 'ended');
      expect(ended).toBeDefined();
      expect(ended.committedTarget[1]).toBe(600);
      expect(sheet.style.translate).toBe('0px 600px');
      expect(translateWhenSpringAnimated).toBe('0px 600px');
      expect(detentCommits.length).toBe(1);
      expect(detentCommits[0][0]).toBe(600);

      let swipeFired = 0;
      card.$swipe = () => { swipeFired += 1; };
      mo.observe(8, ['0px 0px', 1, 0, 1, 'translate -exact-spring(180, 12, 1)', null]);
      mo.flush();
      mo.swipe(card);
      expect(card.style.touchAction).toBe('pan-y pinch-zoom');
      // Starting inside the 20px leading edge yields to system back.
      nowMs = 100;
      card.dispatch({ type: 'pointerdown', pointerId: 2, clientX: 10, clientY: 50, timeStamp: 100 });
      nowMs = 115;
      card.dispatch({ type: 'pointermove', pointerId: 2, clientX: 25, clientY: 50, timeStamp: 115 });
      nowMs = 130;
      card.dispatch({ type: 'pointermove', pointerId: 2, clientX: 140, clientY: 50, timeStamp: 130 });
      nowMs = 145;
      card.dispatch({ type: 'pointerup', pointerId: 2, clientX: 140, clientY: 50, timeStamp: 145 });
      expect(swipeFired).toBe(0);
      // Starting past 20px recognizes & fires swipe.
      nowMs = 200;
      card.dispatch({ type: 'pointerdown', pointerId: 3, clientX: 40, clientY: 50, timeStamp: 200 });
      nowMs = 215;
      card.dispatch({ type: 'pointermove', pointerId: 3, clientX: 55, clientY: 50, timeStamp: 215 });
      nowMs = 230;
      card.dispatch({ type: 'pointermove', pointerId: 3, clientX: 170, clientY: 50, timeStamp: 230 });
      nowMs = 245;
      card.dispatch({ type: 'pointerup', pointerId: 3, clientX: 170, clientY: 50, timeStamp: 245 });
      expect(swipeFired).toBe(1);
      // Disabled element refuses commit dispatch (P13 guard).
      card.closest = (sel) => (sel === '[disabled]' ? card : null);
      nowMs = 300;
      card.dispatch({ type: 'pointerdown', pointerId: 4, clientX: 40, clientY: 50, timeStamp: 300 });
      nowMs = 315;
      card.dispatch({ type: 'pointermove', pointerId: 4, clientX: 55, clientY: 50, timeStamp: 315 });
      nowMs = 330;
      card.dispatch({ type: 'pointermove', pointerId: 4, clientX: 170, clientY: 50, timeStamp: 330 });
      nowMs = 345;
      card.dispatch({ type: 'pointerup', pointerId: 4, clientX: 170, clientY: 50, timeStamp: 345 });
      expect(swipeFired).toBe(1);
      card.closest = undefined;

      mo.setVisible(7, false);
      mo.setStill(true);
      mo.gone(7);
      expect(sheet.style.touchAction).toBe('auto');
      expect(sheet.listeners.size).toBe(0);
      mo.gone(8);
      expect(card.style.touchAction).toBe('auto');
      expect(card.listeners.size).toBe(0);
    } finally {
      mo?.close?.();
      globalThis.__files = prevFiles;
    }
  }, 60_000);
});
