// Unified playable WebGPU build for Vector Swarm (Exact Contract UI + single-source
// Rust Contract HUD WASM + WebCanvas2D OffscreenCanvas OS text bridge).
//
// Usage:
//   bun apps/vector-swarm/web/build.mjs [--out <dir>] [--development]
//       [--toolchain nightly|stable] [--serve] [--port <n>]
// Test-only overrides:
//   bun apps/vector-swarm/web/build.mjs --skip-wasm --world-dir <dir> --out <dir>
//   bun apps/vector-swarm/web/build.mjs --skip-wasm --test-skip-wasm --out <dir>

import {
  copyFileSync,
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = dirname(fileURLToPath(import.meta.url));
const DEFAULT_ROOT = resolve(HERE, '../../..');
const RELEASE_REQUIRED_WORLD_FILES = [
  'embed.mjs',
  'host.mjs',
  'worker.mjs',
  'fixture.wasm',
  'bridge.json',
  'bytes.json',
];
const RELEASE_FORBIDDEN_WORLD_ENTRIES = [
  'looks',
  'protocol.mjs',
  'schema.mjs',
  'plain.mjs',
  'check',
];
const RELEASE_DEV_HOOK_PATTERNS = [
  /\bdevelopment\s*:\s*\(\s*topic\s*,\s*bytes\s*\)/,
  /data\.type\s*===\s*['"]development['"]/,
];

/** Parses CLI arguments; defaults to release delivery mode (`development: false`). */
export function parseBuildArgs(argv, { root = DEFAULT_ROOT } = {}) {
  const opt = (flag, fallback = null) => {
    const i = argv.indexOf(flag);
    if (i < 0) return fallback;
    if (i + 1 >= argv.length || argv[i + 1].startsWith('--')) {
      throw new Error(`flag ${flag} requires a value`);
    }
    return argv[i + 1];
  };

  const out = resolve(opt('--out', join(root, 'target/vector-swarm-web-dist')));
  const development = argv.includes('--development');
  const skipWasm = argv.includes('--skip-wasm');
  const testSkipWasm = argv.includes('--test-skip-wasm');
  const worldDirOpt = opt('--world-dir', null);
  const worldDir = worldDirOpt ? resolve(worldDirOpt) : null;
  const toolchain = opt('--toolchain', null);
  const serve = argv.includes('--serve');
  const port = Number(opt('--port', '8089'));

  if (skipWasm && !worldDir && !testSkipWasm) {
    throw new Error(
      '--skip-wasm is test-only and requires --world-dir <dir> or --test-skip-wasm; refusing to publish an empty world/',
    );
  }
  if (toolchain && toolchain !== 'nightly' && toolchain !== 'stable') {
    throw new Error(`unsupported --toolchain "${toolchain}"; expected nightly or stable`);
  }
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw new Error(`invalid --port "${port}"`);
  }

  return {
    out,
    development,
    skipWasm,
    testSkipWasm,
    worldDir,
    toolchain,
    serve,
    port,
  };
}

/** Resolves the `exact` CLI binary, preferring an existing built binary over `cargo run`. */
export function resolveExactCommand(root = DEFAULT_ROOT) {
  for (const rel of ['target/release/exact', 'target/debug/exact']) {
    const candidate = join(root, rel);
    if (existsSync(candidate)) return [candidate];
  }
  return ['cargo', 'run', '--quiet', '-p', 'exact-cli', '--bin', 'exact', '--'];
}

/** Builds the exact child-process plan for UI + WASM staging (release by default). */
export function buildPlan(
  config,
  {
    root = DEFAULT_ROOT,
    stageDir,
    worldStageDir,
    bun = process.execPath,
    exactCommand = resolveExactCommand(root),
  } = {},
) {
  const uiCommand = [
    ...exactCommand,
    '--static-web',
    'build',
    'apps/vector-swarm',
    '--out',
    stageDir,
    ...(config.development ? ['--dev'] : []),
  ];
  const wasmCommand = config.skipWasm
    ? null
    : [
        bun,
        'game/web/build.mjs',
        '--game',
        'vector-swarm-contract-web',
        ...(config.development ? ['--development'] : []),
        ...(config.toolchain ? ['--toolchain', config.toolchain] : []),
      ];
  const wasmEnv = worldStageDir ? { GAME_WEB_DIST: worldStageDir } : {};
  return { root, uiCommand, wasmCommand, wasmEnv };
}

/** Verifies a built or staged `world/` directory, failing closed on missing
 *  files, wrong bridge contract, or development artifacts in release mode. */
export function verifyWorldDist(worldDir, { development = false } = {}) {
  if (!existsSync(worldDir)) {
    throw new Error(`missing world dist directory: ${worldDir}`);
  }
  for (const file of RELEASE_REQUIRED_WORLD_FILES) {
    if (!existsSync(join(worldDir, file))) {
      throw new Error(`missing required world artifact "${file}" in ${worldDir}`);
    }
  }

  let bridge;
  try {
    bridge = JSON.parse(readFileSync(join(worldDir, 'bridge.json'), 'utf8'));
  } catch (err) {
    throw new Error(`invalid bridge.json in ${worldDir}: ${err.message}`);
  }
  if (bridge?.command !== 'vector-swarm.say') {
    throw new Error(
      `world bridge.json must declare command "vector-swarm.say", got ${JSON.stringify(bridge?.command)}`,
    );
  }
  if (!bridge?.publications?.hud_json) {
    throw new Error('world bridge.json must declare single-source "hud_json" publication');
  }

  let meta;
  try {
    meta = JSON.parse(readFileSync(join(worldDir, 'bytes.json'), 'utf8'));
  } catch (err) {
    throw new Error(`invalid bytes.json in ${worldDir}: ${err.message}`);
  }

  if (!development) {
    if (meta?.profile !== 'release') {
      throw new Error(
        `refusing non-release world artifact (bytes.json profile=${JSON.stringify(meta?.profile)}) in release build`,
      );
    }
    if (!meta?.optimizer) {
      throw new Error('refusing unoptimized world artifact (bytes.json optimizer=null) in release build');
    }
    for (const forbidden of RELEASE_FORBIDDEN_WORLD_ENTRIES) {
      if (existsSync(join(worldDir, forbidden))) {
        throw new Error(`refusing development artifact "${forbidden}" in release world dist`);
      }
    }
    for (const jsFile of ['embed.mjs', 'host.mjs', 'worker.mjs']) {
      const text = readFileSync(join(worldDir, jsFile), 'utf8');
      for (const pattern of RELEASE_DEV_HOOK_PATTERNS) {
        if (pattern.test(text)) {
          throw new Error(`refusing development hook in release world file ${jsFile}`);
        }
      }
    }
  }
  return { bridge, meta };
}

/** Verifies the combined staged Web distribution before atomic publication. */
export function verifyCombinedDist(stageDir, { development = false, expectWorld = true } = {}) {
  for (const file of ['index.html', 'world-bridge.mjs', 'world-boot.mjs']) {
    if (!existsSync(join(stageDir, file))) {
      throw new Error(`combined build missing "${file}" in ${stageDir}`);
    }
  }
  const html = readFileSync(join(stageDir, 'index.html'), 'utf8');
  const bootMatch = /<script\s+type="module"\s+src="\.\/world-boot\.mjs"><\/script>/i.exec(html);
  const bodyEnd = /<\/body>/i.exec(html);
  if (!bootMatch || (bodyEnd && bootMatch.index > bodyEnd.index)) {
    throw new Error('index.html must load ./world-boot.mjs inside <body>');
  }
  if (!html.includes('data-exact-world="world"')) {
    throw new Error('index.html must render the embedded world canvas surface');
  }
  const boot = readFileSync(join(stageDir, 'world-boot.mjs'), 'utf8');
  if (boot.includes('parseContractCommand') || boot.includes('./world/host.mjs')) {
    throw new Error('world-boot.mjs must use ./world/embed.mjs without duplicated command parsing');
  }
  if (expectWorld) {
    verifyWorldDist(join(stageDir, 'world'), { development });
  }
}

/** Atomically swaps `stageDir` into `outDir` (both in the same parent dir),
 *  restoring the prior `outDir` on rename failure. */
export function atomicPublish(stageDir, outDir) {
  const parent = dirname(outDir);
  mkdirSync(parent, { recursive: true });
  const hasExisting = existsSync(outDir);
  const backupDir = join(
    parent,
    `.${basename(outDir)}.prev-${process.pid}-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
  );

  if (hasExisting) {
    renameSync(outDir, backupDir);
  }
  try {
    renameSync(stageDir, outDir);
  } catch (err) {
    if (hasExisting && existsSync(backupDir) && !existsSync(outDir)) {
      renameSync(backupDir, outDir);
    }
    throw err;
  }
  if (hasExisting) {
    rmSync(backupDir, { recursive: true, force: true });
  }
}

/** Per-mount lifecycle wrapper around an async module loader (`import('./world/embed.mjs')`)
 *  ensuring close before import prevents mount/open and late handles close exactly once. */
export function createLazyMount(loadModule) {
  return (canvas, options = {}) => {
    let closed = false;
    let handleClosed = false;
    let inner = null;

    const closeInnerOnce = (target) => {
      const h = target ?? inner;
      if (handleClosed || !h) return;
      handleClosed = true;
      h.close?.();
    };

    const guardedOptions = {
      ...options,
      keyTarget: options.keyTarget ?? globalThis.document?.body ?? globalThis.document?.documentElement,
      onRecord(record, seq) {
        if (closed) return;
        options.onRecord?.(record, seq);
      },
      onError(err) {
        if (closed) return;
        options.onError?.(err);
      },
      onRefused(reason) {
        if (closed) return;
        options.onRefused?.(reason);
      },
    };

    let loaded;
    try {
      loaded = closed ? Promise.resolve(null) : Promise.resolve(loadModule());
    } catch (err) {
      loaded = Promise.reject(err);
    }

    const ready = loaded
      .then((mod) => {
        if (closed || !mod) return false;
        const mountFn =
          typeof mod.mount === 'function'
            ? mod.mount
            : typeof mod.open === 'function'
              ? createHostMount(mod.open)
              : null;
        if (!mountFn) {
          throw new Error('world module exports neither mount() nor open()');
        }
        const created = mountFn(canvas, guardedOptions);
        inner = created;
        if (closed) {
          closeInnerOnce(created);
          return false;
        }
        return Promise.resolve(created.ready).then((ok) => {
          if (closed) {
            closeInnerOnce(created);
            return false;
          }
          return Boolean(ok);
        });
      })
      .catch((err) => {
        if (closed) {
          closeInnerOnce();
          return false;
        }
        options.onError?.(err);
        return false;
      });

    return {
      ready,
      post(text) {
        if (closed || !inner) return false;
        return inner.post(text);
      },
      close() {
        if (closed) return;
        closed = true;
        closeInnerOnce();
      },
    };
  };
}

/** Single-source host mount adapter for async `open(canvas, opts)` handles:
 *  forwards raw command strings to `vector-swarm.say`, passes `hud_json` through,
 *  and closes late-resolving handles exactly once. */
export function createHostMount(openFn) {
  const SAY_TOPIC = 'vector-swarm.say';
  return (canvas, options = {}) => {
    let game = null;
    let closed = false;
    let handleClosed = false;
    let seq = 0;

    const closeGameOnce = (target) => {
      const g = target ?? game;
      if (handleClosed || !g) return;
      handleClosed = true;
      g.close?.();
    };

    let opening;
    try {
      opening = closed
        ? Promise.resolve(null)
        : Promise.resolve(
            openFn(canvas, {
              keyTarget: options.keyTarget ?? globalThis.document?.body ?? globalThis.document?.documentElement,
              onPublish(key, value) {
                if (closed || key !== 'hud_json') return;
                if (typeof value === 'string') {
                  options.onRecord?.({ hud_json: value }, ++seq);
                }
              },
              onError(err) {
                if (closed) return;
                options.onError?.(err);
              },
            }),
          );
    } catch (err) {
      opening = Promise.reject(err);
    }

    const ready = opening
      .then((opened) => {
        if (!opened) return false;
        game = opened;
        if (closed) {
          closeGameOnce(opened);
          return false;
        }
        return true;
      })
      .catch((err) => {
        if (closed) return false;
        options.onError?.(err);
        return false;
      });

    return {
      ready,
      post(text) {
        if (closed || !game || typeof text !== 'string') return false;
        try {
          const out = game.send(SAY_TOPIC, text);
          if (out && typeof out.catch === 'function') {
            out.catch((err) => {
              if (!closed) options.onRefused?.(String(err));
            });
          }
          return true;
        } catch (err) {
          if (!closed) options.onRefused?.(String(err));
          return false;
        }
      },
      close() {
        if (closed) return;
        closed = true;
        closeGameOnce();
      },
    };
  };
}

/** Renders the emitted `world-boot.mjs` connecting `./world/embed.mjs` to `world-bridge.mjs`. */
export function renderWorldBoot() {
  return `// Connects Vector Swarm single-source Contract HUD WebGPU WASM (./world/embed.mjs)
// to the compiled Exact Contract UI.
import { attachWorldBridge } from './world-bridge.mjs';

export const createHostMount = ${createHostMount.toString()};

export const createLazyMount = ${createLazyMount.toString()};

if (typeof globalThis.document === 'object') {
  attachWorldBridge({
    name: 'world',
    mount: createLazyMount(() => import('./world/embed.mjs')),
  });
}
`;
}

/** Runs the atomic staged Vector Swarm WebGPU build. */
export function buildWebApp(
  config,
  {
    root = DEFAULT_ROOT,
    here = HERE,
    run = (cmd, opts) => Bun.spawnSync(cmd, opts),
  } = {},
) {
  const parent = dirname(config.out);
  mkdirSync(parent, { recursive: true });
  const stageRoot = mkdtempSync(join(parent, '.vector-swarm-web-stage-'));
  const stageDir = join(stageRoot, 'app');
  const worldStageDir = join(stageRoot, 'world-src');

  const plan = buildPlan(config, { root, stageDir, worldStageDir });
  let published = false;
  try {
    // 1. Build the Exact Contract UI bundle into the private staging dir.
    const uiRes = run(plan.uiCommand, {
      cwd: root,
      stdio: ['inherit', 'inherit', 'inherit'],
    });
    if ((uiRes?.exitCode ?? 1) !== 0) {
      throw new Error(`UI build failed with exit code ${uiRes?.exitCode ?? 1}`);
    }

    // 2. Build or copy the single-source Contract HUD WebGPU WASM world into `<stage>/world/`.
    let expectWorld = true;
    if (!config.skipWasm) {
      mkdirSync(worldStageDir, { recursive: true });
      const wasmRes = run(plan.wasmCommand, {
        cwd: root,
        env: { ...process.env, ...plan.wasmEnv },
        stdio: ['inherit', 'inherit', 'inherit'],
      });
      if ((wasmRes?.exitCode ?? 1) !== 0) {
        throw new Error(`WASM build failed with exit code ${wasmRes?.exitCode ?? 1}`);
      }
      verifyWorldDist(worldStageDir, { development: config.development });
      cpSync(worldStageDir, join(stageDir, 'world'), { recursive: true });
    } else if (config.worldDir) {
      verifyWorldDist(config.worldDir, { development: config.development });
      cpSync(config.worldDir, join(stageDir, 'world'), { recursive: true });
    } else {
      expectWorld = false;
    }

    // 3. Stage `world-bridge.mjs` and emit `world-boot.mjs`.
    copyFileSync(join(here, 'world-bridge.mjs'), join(stageDir, 'world-bridge.mjs'));
    writeFileSync(join(stageDir, 'world-boot.mjs'), renderWorldBoot());

    // 4. Inject `<script type="module" src="./world-boot.mjs"></script>` before `</body>`.
    const indexPath = join(stageDir, 'index.html');
    const html = readFileSync(indexPath, 'utf8');
    if (!html.includes('world-boot.mjs')) {
      const injected = html.replace(
        /<\/body>/i,
        '<script type="module" src="./world-boot.mjs"></script></body>',
      );
      if (injected === html) {
        throw new Error('failed to inject ./world-boot.mjs before </body> in index.html');
      }
      writeFileSync(indexPath, injected);
    }

    // 5. Verify combined distribution before atomic publish.
    verifyCombinedDist(stageDir, { development: config.development, expectWorld });

    // 6. Atomically publish into `config.out` (preserving prior release on failure).
    atomicPublish(stageDir, config.out);
    published = true;
    return { out: config.out, plan, development: config.development };
  } finally {
    if (!published || existsSync(stageRoot)) {
      rmSync(stageRoot, { recursive: true, force: true });
    }
  }
}

function serveDist(out, port) {
  const mime = (p) =>
    p.endsWith('.html')
      ? 'text/html; charset=utf-8'
      : p.endsWith('.js') || p.endsWith('.mjs')
        ? 'application/javascript; charset=utf-8'
        : p.endsWith('.css')
          ? 'text/css; charset=utf-8'
          : p.endsWith('.wasm')
            ? 'application/wasm'
            : p.endsWith('.json')
              ? 'application/json'
              : 'application/octet-stream';
  Bun.serve({
    port,
    fetch(req) {
      const url = new URL(req.url);
      const rel = url.pathname === '/' ? 'index.html' : url.pathname.replace(/^\/+/, '');
      const file = resolve(out, rel);
      if (!file.startsWith(out) || !existsSync(file)) {
        return new Response('Not found', { status: 404 });
      }
      return new Response(Bun.file(file), {
        headers: {
          'content-type': mime(file),
          'cross-origin-opener-policy': 'same-origin',
          'cross-origin-embedder-policy': 'require-corp',
        },
      });
    },
  });
  console.log(`Serving Vector Swarm (Contract UI + WebGPU WASM) at http://127.0.0.1:${port}/`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const config = parseBuildArgs(process.argv.slice(2));
  const result = buildWebApp(config);
  console.log(
    `Vector Swarm unified WebGPU build (${config.development ? 'development' : 'release'}) ready at ${result.out}`,
  );
  if (config.serve) {
    serveDist(result.out, config.port);
  }
}
