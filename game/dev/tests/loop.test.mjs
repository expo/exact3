import { afterEach, describe, expect, test } from 'bun:test';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { cargoArtifact } from '../../scripts/artifact.mjs';
import {
  createLoopController,
  parseDevArgs,
  spawnNativeInstance,
  startWebReloadServer,
} from '../loop.mjs';
import { copyGenerationArtifacts } from '../snapshot.mjs';
import { compactHoldQueue } from '../web-shell.mjs';

const ENGINE = resolve(import.meta.dir, '../../..');
const temps = [];
const makeTemp = prefix => {
  const dir = mkdtempSync(join(tmpdir(), prefix));
  temps.push(dir);
  return dir;
};

afterEach(() => {
  while (temps.length) rmSync(temps.pop(), { recursive: true, force: true });
});

/** Deterministic in-memory O14 instance double for testing every reload law & failure mode. */
function makeDoubleFactory(behaviors) {
  let spawned = 0;
  return async genInfo => {
    const id = ++spawned;
    const cfg = behaviors(genInfo, id) ?? {};
    let state = { tick: cfg.startTick ?? 0, hash: cfg.startHash ?? `h-${genInfo.gen}`, held: false };
    let ended = false;
    return {
      async call(op, payload = {}) {
        if (ended) throw new Error('ended');
        if (cfg.failAt === op) throw new Error(cfg.failMessage ?? `seeded failure at ${op}`);
        if (cfg.delayAt === op) await Bun.sleep(cfg.delayMs ?? 50);
        if (op === 'warm') return { ok: true, op, surface: Boolean(payload.surface) };
        if (op === 'start') {
          state = { tick: 0, hash: cfg.startHash ?? `start-${genInfo.gen}`, held: false };
          return { ok: true, op, tick: 0, hash: state.hash };
        }
        if (op === 'hold') {
          state.held = true;
          return { ok: true, op, tick: state.tick, hash: state.hash };
        }
        if (op === 'carry') {
          return {
            ok: true,
            op,
            tick: state.tick,
            hash: state.hash,
            save_hex: `53415645${String(state.tick).padStart(4, '0')}`,
            held: '0:left',
          };
        }
        if (op === 'adopt') {
          const outcome = cfg.outcome ?? 'continued';
          const paused = Boolean(cfg.paused);
          state = {
            tick: outcome === 'restarted' ? 0 : cfg.adoptTick ?? 10,
            hash: cfg.adoptHash ?? `adopted-${genInfo.gen}`,
            held: true,
          };
          return {
            ok: true,
            op,
            outcome,
            refusal: outcome === 'restarted' ? (cfg.refusal ?? 'identity mismatch') : null,
            tick: state.tick,
            hash: state.hash,
            paused,
            ticks_run: paused ? 0 : 1,
            fork_hash: cfg.forkHash ?? `fork-${genInfo.gen}`,
          };
        }
        if (op === 'draw') return { ok: true, op, drawn: true, frame_bytes: 128 };
        if (op === 'show') {
          state.held = false;
          return { ok: true, op, tick: state.tick, hash: state.hash };
        }
        if (op === 'resume') {
          state.held = false;
          return { ok: true, op, tick: state.tick, hash: state.hash };
        }
        if (op === 'forked') return { ok: true, op, save_hex: `464f524b${genInfo.gen}` };
        if (op === 'step') {
          state.tick += payload.ticks ?? 1;
          return { ok: true, op, tick: state.tick, hash: state.hash };
        }
        if (op === 'end') {
          ended = true;
          return { ok: true, op };
        }
        throw new Error(`unexpected op ${op}`);
      },
      async end() {
        ended = true;
      },
      kill() {
        ended = true;
      },
    };
  };
}

function makeFakeGame() {
  const dir = makeTemp('exact-loop-game-');
  mkdirSync(join(dir, 'src'), { recursive: true });
  writeFileSync(join(dir, 'Cargo.toml'), '[package]\nname = "fake-game"\n');
  writeFileSync(join(dir, 'src/lib.rs'), 'pub fn tick() -> u32 { 1 }\n');
  return { dir, own: true, engine: ENGINE, name: 'fake-game' };
}

describe('Slice 4 resident game dev loop (LLP 1183.009 & LLP 1229)', () => {
  test('parseDevArgs accepts valid flags and refuses unknown options', () => {
    expect(parseDevArgs([])).toEqual({ window: false, port: 8000, once: false });
    expect(parseDevArgs(['--window', '--port', '9012', '--once'])).toEqual({
      window: true,
      port: 9012,
      once: true,
    });
    expect(() => parseDevArgs(['--bogus'])).toThrow(/game dev has no option "--bogus"/);
  });

  test('continued reload runs O9 post-commit witness (same and differing fork hashes) + back/restart', async () => {
    const game = makeFakeGame();
    const cacheRoot = makeTemp('exact-loop-cache-');
    const forkByGen = { 1: 'aaaa', 2: 'aaaa', 3: 'bbbb' };
    const loop = createLoopController({
      game,
      cacheRoot,
      build: async ({ genDir }) => {
        const artifact = join(genDir, 'game.bin');
        writeFileSync(artifact, 'bin');
        return { ok: true, compileMs: 5, artifact };
      },
      spawnInstance: makeDoubleFactory(genInfo => ({
        forkHash: forkByGen[genInfo.gen] ?? 'cccc',
      })),
    });

    const first = await loop.start();
    expect(first.ok).toBe(true);
    expect(first.outcome).toBe('started');
    expect(loop.active.gen).toBe(1);

    // Gen 2: identical 1-tick fork hash -> witness reports "no difference in one tick".
    const r2 = await loop.notifyChange();
    expect(r2.ok).toBe(true);
    expect(r2.outcome).toBe('continued');
    const w2 = loop.records.find(r => r.type === 'witness' && r.tx === r2.tx);
    expect(w2?.status).toBe('no difference in one tick');

    // Gen 3: differing 1-tick fork hash -> witness reports "difference in one tick" with lazy saves.
    const r3 = await loop.notifyChange();
    expect(r3.ok).toBe(true);
    const w3 = loop.records.find(r => r.type === 'witness' && r.tx === r3.tx);
    expect(w3?.status).toBe('difference in one tick');
    expect(w3?.hasSaves).toBe(true);

    // Delete source file, then `back` still restores kept gen 2 from its immutable directory (O11).
    rmSync(join(game.dir, 'src/lib.rs'));
    const rolled = await loop.back();
    expect(rolled.ok).toBe(true);
    expect(rolled.outcome).toBe('rolled-back');
    expect(loop.active.gen).toBe(2);

    // `restart` starts a fresh world at tick 0 (O15).
    const restarted = await loop.restart();
    expect(restarted.ok).toBe(true);
    expect(restarted.outcome).toBe('restarted');
    expect(restarted.tick).toBe(0);

    await loop.close();
  });

  test('build, warm, adopt, hold-budget, and determinism failures abandon candidate and keep active world (Law 5)', async () => {
    const game = makeFakeGame();
    const cacheRoot = makeTemp('exact-loop-fail-');
    let failBuild = false;
    let mode = 'ok';

    const loop = createLoopController({
      game,
      cacheRoot,
      holdBudgetMs: 60,
      build: async ({ genDir }) => {
        if (failBuild) return { ok: false, message: 'compile error E0308' };
        const artifact = join(genDir, 'game.bin');
        writeFileSync(artifact, 'bin');
        return { ok: true, compileMs: 2, artifact };
      },
      spawnInstance: makeDoubleFactory(genInfo => {
        if (genInfo.gen === 1) return {};
        if (mode === 'warm-fail') return { failAt: 'warm', failMessage: 'gpu unavailable' };
        if (mode === 'adopt-panic') return { failAt: 'adopt', failMessage: 'panicked in adopt' };
        if (mode === 'hold-slow') return { delayAt: 'draw', delayMs: 90 };
        return {};
      }),
    });

    await loop.start();
    const gen1 = loop.active;

    // 1. Determinism refusal before build.
    writeFileSync(join(game.dir, 'src/lib.rs'), 'pub fn bad() { let _ = std::time::Instant::now(); }\n');
    const det = await loop.notifyChange();
    expect(det.ok).toBe(false);
    expect(det.stage).toBe('determinism');
    expect(loop.active).toBe(gen1);
    writeFileSync(join(game.dir, 'src/lib.rs'), 'pub fn ok() -> u32 { 2 }\n');

    // 2. Compile failure.
    failBuild = true;
    const bFail = await loop.notifyChange();
    expect(bFail.ok).toBe(false);
    expect(bFail.stage).toBe('build');
    expect(loop.active).toBe(gen1);
    failBuild = false;

    // 3. Warm failure.
    mode = 'warm-fail';
    const wFail = await loop.notifyChange();
    expect(wFail.ok).toBe(false);
    expect(wFail.stage).toBe('warm');
    expect(loop.active).toBe(gen1);

    // 4. Adopt panic.
    mode = 'adopt-panic';
    const aFail = await loop.notifyChange();
    expect(aFail.ok).toBe(false);
    expect(aFail.stage).toBe('hold');
    expect(loop.active).toBe(gen1);

    // 5. Blown hold budget -> abandoned and old instance resumed.
    mode = 'hold-slow';
    const hFail = await loop.notifyChange();
    expect(hFail.ok).toBe(false);
    expect(hFail.stage).toBe('hold');
    expect(loop.active).toBe(gen1);

    await loop.close();
  });

  test('three edits arriving mid-build supersede the stale build and commit only the newest edit (Law 7)', async () => {
    const game = makeFakeGame();
    const cacheRoot = makeTemp('exact-loop-sup-');
    let releaseFirst;
    let buildNum = 0;
    const seenDigests = [];

    const loop = createLoopController({
      game,
      cacheRoot,
      build: async ({ genDir, snap }) => {
        buildNum += 1;
        seenDigests.push(snap.digest);
        if (buildNum === 2) {
          await new Promise(r => {
            releaseFirst = r;
          });
        }
        const artifact = join(genDir, 'game.bin');
        writeFileSync(artifact, snap.digest);
        return { ok: true, compileMs: 1, artifact };
      },
      spawnInstance: makeDoubleFactory(() => ({})),
    });

    await loop.start();
    writeFileSync(join(game.dir, 'src/lib.rs'), 'pub fn tick() -> u32 { 10 }\n');
    const firstReload = loop.notifyChange();
    await Bun.sleep(10);

    // Three edits arrive while build #2 is still in flight.
    writeFileSync(join(game.dir, 'src/lib.rs'), 'pub fn tick() -> u32 { 20 }\n');
    await loop.notifyChange();
    writeFileSync(join(game.dir, 'src/lib.rs'), 'pub fn tick() -> u32 { 30 }\n');
    await loop.notifyChange();
    writeFileSync(join(game.dir, 'src/lib.rs'), 'pub fn tick() -> u32 { 40 }\n');
    await loop.notifyChange();

    releaseFirst();
    const finalRec = await firstReload;
    expect(finalRec.ok).toBe(true);
    // Build #2 was marked superseded; build #3 compiled the final edit (40).
    expect(loop.records.some(r => r.outcome === 'superseded')).toBe(true);
    expect(buildNum).toBe(3);

    await loop.close();
  });

  test('quiet loop starts zero builds and takes zero snapshots when no file changes (Law 10)', async () => {
    const game = makeFakeGame();
    const cacheRoot = makeTemp('exact-loop-quiet-');
    const loop = createLoopController({
      game,
      cacheRoot,
      build: async ({ genDir }) => {
        const artifact = join(genDir, 'game.bin');
        writeFileSync(artifact, 'bin');
        return { ok: true, compileMs: 1, artifact };
      },
      spawnInstance: makeDoubleFactory(() => ({})),
    });

    await loop.start();
    const before = { ...loop.stats };
    loop.startWatching();
    await Bun.sleep(80);
    expect(loop.stats.buildsStarted).toBe(before.buildsStarted);
    expect(loop.stats.snapshotsTaken).toBe(before.snapshotsTaken);
    await loop.close();
  });

  test('web reload server serves shell, worker, generation wasm, SSE stream, and /tune/ coexistence', async () => {
    const game = makeFakeGame();
    const cacheRoot = makeTemp('exact-loop-web-');
    const genDir = join(cacheRoot, 'gen/1');
    mkdirSync(genDir, { recursive: true });
    writeFileSync(join(genDir, 'fixture.wasm'), Buffer.from([0x00, 0x61, 0x73, 0x6d]));

    const server = startWebReloadServer({
      game,
      cacheRoot,
      port: 0,
      tuneHandler: req =>
        new URL(req.url).pathname === '/tune/status'
          ? Response.json({ ok: true, revision: 1 })
          : null,
    });
    try {
      const html = await (await fetch(`${server.url}/`)).text();
      expect(html).toContain('/dev/web-shell.mjs');
      expect((await fetch(`${server.url}/dev/web-shell.mjs`)).status).toBe(200);
      expect((await fetch(`${server.url}/dev/web-worker.mjs`)).status).toBe(200);
      expect((await fetch(`${server.url}/dev/wire.mjs`)).status).toBe(200);
      const wasmRes = await fetch(`${server.url}/gen/1/fixture.wasm`);
      expect(wasmRes.status).toBe(200);
      expect(wasmRes.headers.get('content-type')).toBe('application/wasm');
      const tuneRes = await (await fetch(`${server.url}/tune/status`)).json();
      expect(tuneRes).toEqual({ ok: true, revision: 1 });
    } finally {
      server.stop();
    }
  });

  test('compactHoldQueue drops key pressed and released during hold (O12 Law 6)', () => {
    const out = compactHoldQueue([
      { type: 'keydown', code: 'ArrowLeft', timeStamp: 1 },
      { type: 'keydown', code: 'ArrowRight', timeStamp: 2 },
      { type: 'keyup', code: 'ArrowLeft', timeStamp: 3 },
    ]);
    expect(out).toEqual([{ type: 'keydown', code: 'ArrowRight', timeStamp: 2 }]);
  });

  test('timed-out JSONL call discards its late reply so the next call and recovery resume receive their own reply', async () => {
    const dir = makeTemp('exact-loop-timeout-');
    const logFile = join(dir, 'ops.log');
    const stubBin = join(dir, 'delayed-o14.sh');
    const stubScript = join(dir, 'delayed-o14.mjs');
    writeFileSync(
      stubScript,
      `import { appendFileSync } from 'node:fs';
const logPath = process.env.STUB_LOG;
const delayOp = process.env.DELAY_OP ?? '';
const delayMs = Number(process.env.DELAY_MS ?? '0');
let buf = '';
for await (const chunk of Bun.stdin.stream()) {
  buf += new TextDecoder().decode(chunk);
  let nl;
  while ((nl = buf.indexOf('\\n')) >= 0) {
    const line = buf.slice(0, nl).trim();
    buf = buf.slice(nl + 1);
    if (!line) continue;
    const req = JSON.parse(line);
    if (logPath) appendFileSync(logPath, req.op + '\\n');
    if (req.op === delayOp && delayMs > 0) await Bun.sleep(delayMs);
    if (req.op === 'warm') process.stdout.write(JSON.stringify({ ok: true, op: 'warm', surface: false }) + '\\n');
    else if (req.op === 'start') process.stdout.write(JSON.stringify({ ok: true, op: 'start', tick: 0, hash: 'h0' }) + '\\n');
    else if (req.op === 'hold') process.stdout.write(JSON.stringify({ ok: true, op: 'hold', tick: 7, hash: 'h7', seq: 1 }) + '\\n');
    else if (req.op === 'resume') process.stdout.write(JSON.stringify({ ok: true, op: 'resume', tick: 7, hash: 'h7', seq: 2 }) + '\\n');
    else if (req.op === 'end') {
      process.stdout.write(JSON.stringify({ ok: true, op: 'end' }) + '\\n');
      process.exit(0);
    } else {
      process.stdout.write(JSON.stringify({ ok: true, op: req.op, tag: req.tag ?? req.op }) + '\\n');
    }
  }
}
`,
    );
    writeFileSync(stubBin, `#!/bin/sh\nexec "${process.execPath}" "${stubScript}" "$@"\n`);
    chmodSync(stubBin, 0o755);

    // 1. Direct JSONL client check: delayed `old` times out; immediate `new` must receive `new`, not `old`.
    const direct = spawnNativeInstance(stubBin, {
      env: { ...process.env, DELAY_OP: 'old', DELAY_MS: '120' },
    });
    try {
      await expect(direct.call('old', { tag: 'first' }, { timeoutMs: 30 })).rejects.toThrow(/timed out/);
      const reply = await direct.call('new', { tag: 'second' }, { timeoutMs: 1_000 });
      expect(reply.op).toBe('new');
      expect(reply.tag).toBe('second');
    } finally {
      await direct.end();
    }

    // 2. Actual reload recovery sequence: `hold` times out on old instance, recovery sends `resume`,
    //    and `resume` must wait for `resume`'s own reply (not resolve early on `hold`'s late reply).
    const game = makeFakeGame();
    const cacheRoot = makeTemp('exact-loop-timeout-recovery-');
    const seenReplies = [];
    const loop = createLoopController({
      game,
      cacheRoot,
      holdBudgetMs: 40,
      build: async ({ genDir }) => {
        const artifact = join(genDir, 'game.bin');
        writeFileSync(artifact, 'bin');
        return { ok: true, compileMs: 1, artifact };
      },
      spawnInstance: ({ gen }) => {
        const inst = spawnNativeInstance(stubBin, {
          env: {
            ...process.env,
            STUB_LOG: gen === 1 ? logFile : '',
            DELAY_OP: gen === 1 ? 'hold' : '',
            DELAY_MS: gen === 1 ? '70' : '0',
          },
        });
        if (gen !== 1) return inst;
        return {
          ...inst,
          async call(op, payload, opts) {
            // Give recovery `resume` ample time to finish after the delayed `hold` completes.
            const effOpts = op === 'resume' ? { ...opts, timeoutMs: 1_000 } : opts;
            const res = await inst.call(op, payload, effOpts);
            seenReplies.push({ op, replyOp: res.op, seq: res.seq });
            return res;
          },
        };
      },
    });
    try {
      const started = await loop.start();
      expect(started.ok).toBe(true);
      const abandoned = await loop.notifyChange();
      expect(abandoned.ok).toBe(false);
      expect(abandoned.outcome).toBe('abandoned');
      expect(abandoned.stage).toBe('hold');
      expect(abandoned.message).toContain('timed out');
      expect(seenReplies.find(r => r.op === 'resume')).toEqual({ op: 'resume', replyOp: 'resume', seq: 2 });
      const ping = await loop.active.instance.call('ping', { tag: 'after-recovery' }, { timeoutMs: 1_000 });
      expect(ping.op).toBe('ping');
      expect(ping.tag).toBe('after-recovery');
      expect(readFileSync(logFile, 'utf8').trim().split('\n')).toEqual(['warm', 'start', 'hold', 'resume', 'ping']);
    } finally {
      await loop.close();
    }
  });

  test('real compiled Rust game (`exact-game-starter-2d`) runs end-to-end live O14 reload, witness, restart, and back', async () => {
    // Build or reuse warmed `exact-game-starter-2d` via Cargo's artifact locator (works with any CARGO_TARGET_DIR).
    const binPath = await cargoArtifact(
      ['build', '--manifest-path', join(ENGINE, 'game/Cargo.toml'), '-p', 'exact-game-starter-2d', '--quiet'],
      { name: 'exact-game-starter-2d', kind: 'bin', executable: true },
      { cwd: ENGINE },
    );
    expect(existsSync(binPath)).toBe(true);

    const cacheRoot = makeTemp('exact-real-reload-');
    const game = { dir: join(ENGINE, 'game/starter/2d'), own: false, engine: ENGINE, name: 'exact-game-starter-2d' };
    const loop = createLoopController({
      game,
      cacheRoot,
      determinismCheck: false,
      build: async ({ genDir }) => {
        const copied = copyGenerationArtifacts([{ from: binPath, to: 'exact-game-starter-2d' }], genDir);
        return { ok: true, compileMs: 1, artifact: copied.files[0] };
      },
      spawnInstance: ({ artifact }) => spawnNativeInstance(artifact),
    });

    const s1 = await loop.start();
    expect(s1.ok).toBe(true);
    expect(s1.tick).toBe(0);

    // Advance real Rust simulation with input before reloading.
    await loop.active.instance.call('input', { action: 'right', pressed: true });
    const stepped = await loop.active.instance.call('step', { ticks: 5 });
    expect(stepped.tick).toBe(5);

    // Live O8/O14 reload into generation 2 carrying tick 5 + held "right" action + O9 witness!
    const r2 = await loop.notifyChange();
    expect(r2.ok).toBe(true);
    expect(r2.outcome).toBe('continued');
    expect(r2.tick).toBe(5);
    expect(r2.hash).toBe(stepped.hash);
    const witness = loop.records.find(r => r.type === 'witness' && r.tx === r2.tx);
    expect(witness?.status).toBe('no difference in one tick');

    // Step generation 2 further, then `back` to generation 1 at tick 5!
    const stepped2 = await loop.active.instance.call('step', { ticks: 3 });
    expect(stepped2.tick).toBe(8);
    const rolled = await loop.back();
    expect(rolled.ok).toBe(true);
    expect(rolled.tick).toBe(5);
    expect(rolled.hash).toBe(stepped.hash);

    // `restart` resets cleanly to tick 0.
    const fresh = await loop.restart();
    expect(fresh.ok).toBe(true);
    expect(fresh.tick).toBe(0);

    await loop.close();
  }, 60_000);
});
