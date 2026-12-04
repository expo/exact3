// Unified one-command playable Web build for Exact3 Spectacle
// (Exact Contract UI + WebGPU/WASM 4-scene 3D spectacle world).
// Usage: bun apps/spectacle/web/build.mjs [--out <dir>] [--skip-wasm] [--serve] [--port <n>]

import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, '../../..');
const args = process.argv.slice(2);
const opt = (flag, fallback = null) => {
  const i = args.indexOf(flag);
  return i >= 0 && args[i + 1] ? args[i + 1] : fallback;
};

const out = resolve(opt('--out', join(root, 'target/spectacle-web-dist')));
const skipWasm = args.includes('--skip-wasm');
const serve = args.includes('--serve');
const port = Number(opt('--port', '8089'));

mkdirSync(out, { recursive: true });

// 1. Build the Exact Contract UI bundle (`apps/spectacle/app.contract`) via `host/web-js`.
const uiBuild = Bun.spawnSync(
  [process.execPath, 'host/web-js/build.mjs', 'apps/spectacle', '--out', out],
  { cwd: root, stdio: ['inherit', 'inherit', 'inherit'] },
);
if (uiBuild.exitCode !== 0) {
  process.exit(uiBuild.exitCode ?? 1);
}

// 2. Build (or stage) the Spectacle WASM 3D world directly under `<out>/world/`
//    so the git working tree stays clean.
const worldOut = join(out, 'world');
if (!skipWasm) {
  mkdirSync(worldOut, { recursive: true });
  const gameBuild = Bun.spawnSync(
    [process.execPath, 'game/web/build.mjs', '--game', 'spectacle', '--development'],
    {
      cwd: root,
      env: { ...process.env, GAME_WEB_DIST: worldOut },
      stdio: ['inherit', 'inherit', 'inherit'],
    },
  );
  if (gameBuild.exitCode !== 0) {
    process.exit(gameBuild.exitCode ?? 1);
  }
}

// 3. Stage `world-bridge.mjs` and emit `world-boot.mjs` connecting Spectacle WASM to Contract UI.
copyFileSync(join(here, 'world-bridge.mjs'), join(out, 'world-bridge.mjs'));

const worldBoot = `// Connects Exact3 Spectacle WASM (./world/host.mjs) to the compiled
// Exact Contract UI (exactSurface("world") + postMessage(cmd, "world")).
import { attachWorldBridge } from './world-bridge.mjs';

const SAY = 'spectacle.say';

export function createHostMount(openFn) {
  return (canvas, options = {}) => {
    const state = {};
    let game = null;
    let closed = false;
    let seq = 0;

    const onWheel = (ev) => {
      if (!game || closed) return;
      ev.preventDefault();
      const step = Math.max(-4, Math.min(4, Math.round(ev.deltaY / 45)));
      if (step !== 0) {
        game.send(SAY, \`zoom \${step}\`);
      }
    };
    canvas?.addEventListener?.('wheel', onWheel, { passive: false });

    const ready = Promise.resolve(
      openFn(canvas, {
        keyTarget: globalThis.document.body,
        onPublish(key, value) {
          if (closed) return;
          if (value === null) delete state[key];
          else state[key] = value;
          options.onRecord?.({ ...state }, ++seq);
        },
        onError: options.onError,
      }),
    ).then((opened) => {
      if (closed) {
        opened?.close?.();
        return false;
      }
      game = opened;
      return true;
    });

    return {
      ready,
      post(text) {
        if (closed || !game) return false;
        game.send(SAY, String(text));
        return true;
      },
      close() {
        closed = true;
        canvas?.removeEventListener?.('wheel', onWheel);
        game?.close?.();
      },
    };
  };
}

if (typeof globalThis.document === 'object') {
  attachWorldBridge({
    name: 'world',
    mount(canvas, options) {
      let inner = null;
      let closed = false;
      const ready = import('./world/host.mjs')
        .then(({ open }) => {
          if (closed) return false;
          inner = createHostMount(open)(canvas, options);
          return inner.ready;
        })
        .catch((err) => {
          if (!closed) options.onError?.(err);
          return false;
        });
      return {
        ready,
        post: (text) => inner?.post(text) ?? false,
        close() {
          closed = true;
          inner?.close();
        },
      };
    },
  });
}
`;
writeFileSync(join(out, 'world-boot.mjs'), worldBoot);

// 4. Inject `<script type="module" src="./world-boot.mjs"></script>` before `app.js` in `index.html`,
//    fix title/viewport/base for both root and subpath static hosting.
const indexPath = join(out, 'index.html');
let html = readFileSync(indexPath, 'utf8');
html = html.replace(/<base\s+href="\/"\s*>/i, '');
html = html.replace(/<title>[^<]*<\/title>/i, '<title>Exact3 Spectacle</title>');
html = html.replace(
  /<meta\s+name="viewport"[^>]*>/i,
  '<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">',
);
if (!html.includes('world-boot.mjs')) {
  html = html.replace(
    /<script\s+type="module"\s+src="([^"]*app\.js)"/i,
    '<script type="module" src="./world-boot.mjs"></script><script type="module" src="$1"',
  );
}
if (!html.includes('spectacle-viewport-style')) {
  html = html.replace(
    '<div id="exact-root">',
    '<style id="spectacle-viewport-style">html,body{margin:0;padding:0;width:100%;height:100%;overflow:hidden;background:#080c12;touch-action:none;user-select:none;-webkit-user-select:none;}</style><div id="exact-root">',
  );
}
writeFileSync(indexPath, html);

console.log(`Exact3 Spectacle unified Web build ready at ${out}`);

if (serve) {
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
      if ((file !== out && !file.startsWith(out + sep)) || !existsSync(file)) {
        return new Response('Not found', { status: 404 });
      }
      return new Response(Bun.file(file), {
        headers: {
          'content-type': mime(file),
        },
      });
    },
  });
  console.log(`Serving Exact3 Spectacle at http://127.0.0.1:${port}/`);
}
