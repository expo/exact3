import { describe, expect, test } from 'bun:test';
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { attachWorldBridge, extractHudJson } from './world-bridge.mjs';
import {
  buildPlan,
  buildWebApp,
  createHostMount,
  createLazyMount,
  parseBuildArgs,
  verifyWorldDist,
} from './build.mjs';

const ROOT = resolve(import.meta.dir, '../../..');

function writeFakeWorldDist(dir, { development = false, corruptBridge = false } = {}) {
  mkdirSync(dir, { recursive: true });
  writeFileSync(
    join(dir, 'embed.mjs'),
    development
      ? 'export function mount() { const development = (topic, bytes) => {}; return {}; }\n'
      : 'export function mount() { return { ready: Promise.resolve(true), post: () => true, close() {} }; }\n',
  );
  writeFileSync(
    join(dir, 'host.mjs'),
    development
      ? 'export const host = { development: (topic, bytes) => ({ topic, bytes }) };\n'
      : 'export function open() {}\n',
  );
  writeFileSync(join(dir, 'worker.mjs'), 'export {};\n');
  writeFileSync(join(dir, 'fixture.wasm'), new Uint8Array([0x00, 0x61, 0x73, 0x6d]));
  writeFileSync(
    join(dir, 'bridge.json'),
    JSON.stringify(
      corruptBridge
        ? { command: 'wrong.topic', publications: {} }
        : {
            command: 'plant-life.say',
            publications: { hud_json: { plain: { type: 'string' }, maxEncodedBytes: 65004 } },
          },
    ),
  );
  writeFileSync(
    join(dir, 'bytes.json'),
    JSON.stringify({
      game: 'plant-life-contract-web',
      profile: development ? 'debug' : 'release',
      optimizer: development ? null : 'wasm-opt 125',
    }),
  );
  if (development) {
    writeFileSync(join(dir, 'protocol.mjs'), 'export {};\n');
  }
}

describe('Plant Life Web single-source world bridge (LLP 1225.003)', () => {
  test('builds apps/plant-life/app.contract with --production and wires exactSurface + postMessage', async () => {
    const out = mkdtempSync(join(tmpdir(), 'plant-life-web-js-'));
    const prevExact = globalThis.exact;
    const prevDoc = globalThis.document;
    globalThis.exact = {};
    globalThis.document = { querySelectorAll: () => [], querySelector: () => null };

    try {
      // 1. Build apps/plant-life/app.contract via host/web-js in production mode.
      const res = Bun.spawnSync(
        [process.execPath, 'host/web-js/build.mjs', 'apps/plant-life', '--out', out, '--production'],
        { cwd: ROOT, encoding: 'utf8' },
      );
      expect(res.exitCode).toBe(0);
      expect(res.stderr.toString()).toBe('');
      expect(res.stdout.toString()).toContain('0 warnings');
      expect(existsSync(join(out, 'app.js'))).toBe(true);
      expect(existsSync(join(out, 'index.html'))).toBe(true);

      // 2. Stage real host/web-js facts.js & commands.js with a minimal rt.js seam.
      const harnessDir = join(out, 'harness');
      mkdirSync(harnessDir, { recursive: true });
      copyFileSync(resolve(ROOT, 'host/web-js/facts.js'), join(harnessDir, 'facts.js'));
      copyFileSync(resolve(ROOT, 'host/web-js/commands.js'), join(harnessDir, 'commands.js'));
      const { bundleHostModule } = await import(resolve(ROOT, 'host/web-js/glue.mjs'));
      writeFileSync(
        join(harnessDir, 'navigation.js'),
        await bundleHostModule(ROOT, 'navigation.js'),
      );
      writeFileSync(
        join(harnessDir, 'rt.js'),
        `export const data = {}, Sounds = {}, Resources = [], commits = [];
         export const commit = (f, why) => { commits.push(why); f(); return true; };
         export function R() {}
         export const Refusal = Error;
         export const Kept = kind => 'exact.' + kind + '.';
         export const say = () => {};`,
      );

      const { surfaces } = await import(join(harnessDir, 'facts.js'));
      const { postMessage } = await import(join(harnessDir, 'commands.js'));
      const { data } = await import(join(harnessDir, 'rt.js'));

      surfaces({
        hud: [
          'world',
          {
            coins: 'n',
            heldName: 's',
            look: 'n',
            lookName: 's',
            timeLabel: 's',
            note: 's',
            shop: ['[]', { kind: 'n', name: 's', rarity: 's', price: 'n', owned: 'n' }],
          },
        ],
      });

      const readHud = () => data.reserved.exactSurface(null, null, 'hud');
      expect(readHud()).toEqual([0, '', 0, '', '', '', []]);

      const posted = [];
      const sayLog = [];
      let emitRecord = null;
      let resolveReady = null;
      let closeCount = 0;

      const sendPost = postMessage((m) => sayLog.push(m));
      sendPost('hold 0', 'world');

      const fakeCanvas = { tagName: 'CANVAS' };
      const bridge = attachWorldBridge({
        exact: globalThis.exact,
        options: { canvas: fakeCanvas },
        mount(canvas, opts) {
          expect(canvas).toBe(fakeCanvas);
          emitRecord = opts.onRecord;
          const ready = new Promise((r) => {
            resolveReady = r;
          });
          return {
            ready,
            post(text) {
              posted.push(text);
              return true;
            },
            close() {
              closeCount += 1;
            },
          };
        },
      });

      globalThis.exact.gpu.surface(42, 'world', []);
      sendPost('buy 0', 'world');
      expect(posted).toEqual([]);

      // Emit single-source Rust `hud_json` publication directly (including minutes & Legendary rarity).
      emitRecord(
        {
          hud_json: JSON.stringify({
            coins: 20,
            heldName: 'Carrot',
            look: 1,
            lookName: 'Golden hour',
            timeLabel: '06:24',
            note: 'Bought Carrot seed (-10c)',
            shop: [{ kind: 3, name: 'Sunburst', rarity: 'Legendary', price: 120, owned: 1 }],
          }),
        },
        1,
      );

      expect(readHud()).toEqual([
        20,
        'Carrot',
        1,
        'Golden hour',
        '06:24',
        'Bought Carrot seed (-10c)',
        [[3, 'Sunburst', 'Legendary', 120, 1]],
      ]);

      // Queued posts drain in exact FIFO order once ready.
      resolveReady(true);
      await bridge.ready;
      expect(posted).toEqual(['hold 0', 'buy 0']);

      // Live postMessage forwards raw plain text directly.
      sendPost('away 3600', 'world');
      expect(posted).toEqual(['hold 0', 'buy 0', 'away 3600']);

      // Destroy closes handle exactly once and resets exactSurface("world") to zero.
      globalThis.exact.gpu.destroy(42);
      globalThis.exact.gpu.destroy(42);
      bridge.close();
      expect(closeCount).toBe(1);
      expect(readHud()).toEqual([0, '', 0, '', '', '', []]);
      expect(sayLog).toEqual([]);
    } finally {
      globalThis.exact = prevExact;
      globalThis.document = prevDoc;
      rmSync(out, { recursive: true, force: true });
    }
  }, 30_000);

  test('extractHudJson passes Rust hud_json strings through and has no duplicated formatter', () => {
    expect(extractHudJson({ hud_json: '{"coins":42}' })).toBe('{"coins":42}');
    expect(extractHudJson('{"coins":7}')).toBe('{"coins":7}');
    expect(extractHudJson({ status: { coins: 10 } })).toBeNull();
    const src = readFileSync(join(import.meta.dir, 'world-bridge.mjs'), 'utf8');
    expect(src).not.toContain('formatHudRecord');
    expect(src).not.toContain('LOOK_NAMES');
    expect(src).not.toContain('RARITIES');
  });

  test('W1 mount lifecycle: close before import() resolves yields 0 open/mount calls', async () => {
    let resolveImport = null;
    let mountCalls = 0;
    const lazy = createLazyMount(
      () =>
        new Promise((r) => {
          resolveImport = r;
        }),
    );
    const handle = lazy({}, {});
    handle.close();
    handle.close();
    resolveImport({
      mount() {
        mountCalls += 1;
        return { ready: Promise.resolve(true), post: () => true, close() {} };
      },
    });
    expect(await handle.ready).toBe(false);
    expect(mountCalls).toBe(0);
  });

  test('W1 mount lifecycle: close during async open() closes late handle exactly once and isolates replacement mount on same view ID', async () => {
    const exact = {
      records: [],
      surfaceRecord(name, value) {
        this.records.push([name, value]);
      },
    };
    const mounts = [];
    const bridge = attachWorldBridge({
      exact,
      options: { canvas: { id: 'c' } },
      mount: createHostMount((_canvas, opts) => {
        let resolveOpen = null;
        const entry = {
          opts,
          closed: 0,
          sent: [],
          resolve(value) {
            resolveOpen(value);
          },
        };
        mounts.push(entry);
        return new Promise((r) => {
          resolveOpen = r;
        });
      }),
    });

    // Mount A on view ID 7, queue a command, then destroy before A's open() resolves.
    exact.gpu.surface(7, 'world', []);
    exact.gpu.post('world', 'buy 0');
    expect(mounts.length).toBe(1);
    exact.gpu.destroy(7);

    // Mount B on the SAME view ID 7 with its own post.
    exact.gpu.surface(7, 'world', []);
    exact.gpu.post('world', 'hold 2');
    expect(mounts.length).toBe(2);

    // Late resolution of Mount A must close A's handle exactly once and NOT affect Mount B.
    mounts[0].resolve({
      send: (topic, text) => mounts[0].sent.push([topic, text]),
      close: () => {
        mounts[0].closed += 1;
      },
    });
    await Promise.resolve();
    await Promise.resolve();
    expect(mounts[0].closed).toBe(1);
    expect(mounts[0].sent).toEqual([]);

    // Stale publication from Mount A must be ignored.
    mounts[0].opts.onPublish('hud_json', '{"coins":999}');
    expect(exact.records.filter(([, v]) => v === '{"coins":999}')).toEqual([]);

    // Resolve Mount B: receives ONLY Mount B's post ('hold 2'), zero leakage of 'buy 0'!
    mounts[1].resolve({
      send: (topic, text) => mounts[1].sent.push([topic, text]),
      close: () => {
        mounts[1].closed += 1;
      },
    });
    expect(await bridge.ready).toBe(true);
    expect(mounts[1].sent).toEqual([['plant-life.say', 'hold 2']]);

    mounts[1].opts.onPublish('hud_json', '{"coins":55}');
    expect(exact.records[exact.records.length - 1]).toEqual(['world', '{"coins":55}']);

    // Double close closes Mount B exactly once.
    exact.gpu.destroy(7);
    exact.gpu.destroy(7);
    expect(mounts[1].closed).toBe(1);
    expect(mounts[0].closed).toBe(1);
  });

  test('W1 backpressure: failed post() is never popped or dropped from per-mount queue', async () => {
    const exact = { surfaceRecord() {} };
    let allow = false;
    let resolveReady = null;
    const delivered = [];
    const bridge = attachWorldBridge({
      exact,
      options: { canvas: {} },
      mount() {
        return {
          ready: new Promise((r) => {
            resolveReady = r;
          }),
          post(text) {
            if (!allow) return false;
            delivered.push(text);
            return true;
          },
          close() {},
        };
      },
    });

    exact.gpu.surface(1, 'world', []);
    exact.gpu.post('world', 'first');
    exact.gpu.post('world', 'second');

    resolveReady(true);
    await bridge.ready;
    expect(delivered).toEqual([]);
    expect(bridge.pendingCount).toBe(2);

    allow = true;
    bridge.flush();
    expect(delivered).toEqual(['first', 'second']);
    expect(bridge.pendingCount).toBe(0);
  });

  test('W1 release-by-default build plan, fail-closed dist checks, and atomic rebuild preservation', () => {
    const tmp = mkdtempSync(join(tmpdir(), 'plant-life-build-plan-'));
    try {
      const out = join(tmp, 'dist');
      const relCfg = parseBuildArgs(['--out', out], { root: ROOT });
      expect(relCfg.development).toBe(false);
      const relPlan = buildPlan(relCfg, {
        root: ROOT,
        stageDir: join(tmp, 'stage/app'),
        worldStageDir: join(tmp, 'stage/world-src'),
      });
      expect(relPlan.uiCommand).toContain('--production');
      expect(relPlan.wasmCommand).toContain('--game');
      expect(relPlan.wasmCommand).toContain('plant-life-contract-web');
      expect(relPlan.wasmCommand).not.toContain('--development');
      expect(relPlan.wasmEnv.GAME_WEB_DIST).toBe(join(tmp, 'stage/world-src'));

      // --development is explicit opt-in.
      const devCfg = parseBuildArgs(['--out', out, '--development'], { root: ROOT });
      const devPlan = buildPlan(devCfg, { root: ROOT, stageDir: join(tmp, 'stage/app') });
      expect(devPlan.uiCommand).not.toContain('--production');
      expect(devPlan.wasmCommand).toContain('--development');

      // Bare --skip-wasm is refused (must pass --world-dir or --test-skip-wasm).
      expect(() => parseBuildArgs(['--out', out, '--skip-wasm'], { root: ROOT })).toThrow(
        /test-only/,
      );

      // Missing dist fails closed.
      expect(() => verifyWorldDist(join(tmp, 'missing'), { development: false })).toThrow(
        /missing world dist/,
      );

      // Development world dist fails closed in release mode.
      const devWorld = join(tmp, 'dev-world');
      writeFakeWorldDist(devWorld, { development: true });
      expect(() => verifyWorldDist(devWorld, { development: false })).toThrow(/non-release/);

      // Wrong bridge contract fails closed.
      const badBridge = join(tmp, 'bad-bridge-world');
      writeFakeWorldDist(badBridge, { development: false, corruptBridge: true });
      expect(() => verifyWorldDist(badBridge, { development: false })).toThrow(/plant-life\.say/);

      // Valid release world dist publishes atomically via buildWebApp.
      const goodWorld = join(tmp, 'good-world');
      writeFakeWorldDist(goodWorld, { development: false });
      const fakeUiRun = (cmd) => {
        const outIdx = cmd.indexOf('--out');
        const stageOut = cmd[outIdx + 1];
        mkdirSync(stageOut, { recursive: true });
        writeFileSync(
          join(stageOut, 'index.html'),
          '<!doctype html><script type="module" src="./app.js"></script>\n',
        );
        writeFileSync(join(stageOut, 'app.js'), 'export const version = "release-v1";\n');
        return { exitCode: 0 };
      };

      const cfg1 = parseBuildArgs(['--out', out, '--skip-wasm', '--world-dir', goodWorld], {
        root: ROOT,
      });
      buildWebApp(cfg1, { root: ROOT, run: fakeUiRun });
      expect(existsSync(join(out, 'world/embed.mjs'))).toBe(true);
      expect(readFileSync(join(out, 'app.js'), 'utf8')).toContain('release-v1');
      const bootText = readFileSync(join(out, 'world-boot.mjs'), 'utf8');
      expect(bootText).toContain('./world/embed.mjs');
      expect(bootText).not.toContain('parseContractCommand');

      // A failed rebuild preserves the prior published release untouched!
      const failingCfg = parseBuildArgs(['--out', out, '--skip-wasm', '--world-dir', devWorld], {
        root: ROOT,
      });
      expect(() => buildWebApp(failingCfg, { root: ROOT, run: fakeUiRun })).toThrow(/non-release/);
      expect(readFileSync(join(out, 'app.js'), 'utf8')).toContain('release-v1');
      expect(existsSync(join(out, 'world/embed.mjs'))).toBe(true);
      expect(existsSync(join(out, 'world/protocol.mjs'))).toBe(false);
    } finally {
      rmSync(tmp, { recursive: true, force: true });
    }
  });
});
