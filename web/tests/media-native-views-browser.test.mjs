// Real Chrome verification of:
// 1. Web <video> playback + controlled paused/muted/currentTime/events + gallery/route transitions
//    (departing/inert slides pause playback cleanly and never leak playing audio; W1 seed check).
// 2. Web app-owned native views & modules (`app.json` "modules" + `modules/web/index.js` ABI 1):
//    custom element mounting, reactive `setProps`, `load`/`message`/`press` event dispatch into
//    Contract state, clean `destroy` on unmount, and nonce-dropped post-destroy events.
import { afterAll, beforeAll, expect, test } from 'bun:test';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { extname, resolve } from 'node:path';
import { cdpBrowser } from '../../tools/browser/launch.mjs';
import { fixtureReady } from './support/browser.mjs';

const root = resolve(import.meta.dir, '../..');
const MIME = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.webm': 'video/webm',
  '.mp4': 'video/mp4',
  '.json': 'application/json',
};

let temp, browser, session, server, mediaSite, nativeSite, exactBin;

const send = (method, params = {}) => browser.cdp.send(method, params, session);
const evaluate = async (expression) => {
  const result = await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
  if (result.exceptionDetails) throw Error(JSON.stringify(result.exceptionDetails));
  return result.result.value;
};

async function openUrl(url, readyExpr) {
  await send('Page.navigate', { url });
  await fixtureReady({ evaluate }, url, `location.href===${JSON.stringify(url)}&&document.readyState==='complete'&&(${readyExpr})`);
}

function buildWeb(appDir, outDir) {
  const res = Bun.spawnSync(
    ['cargo', 'test', '-q', '-p', 'exact-static-web', '--lib', 'media::tests::export_site_for_browser_test', '--', '--ignored'],
    {
      cwd: root,
      env: { ...process.env, EXACT_BROWSER_APP: appDir, EXACT_BROWSER_OUT: outDir },
      stdout: 'pipe',
      stderr: 'pipe',
    },
  );
  if (res.exitCode !== 0) {
    throw Error(`exact-static-web build failed:\n${res.stdout.toString()}\n${res.stderr.toString()}`);
  }
}

beforeAll(async () => {
  temp = mkdtempSync(resolve(tmpdir(), 'exact-media-native-'));

  // --- Fixture 1: Video gallery with conditional slide transition & controlled playback ---
  const mediaApp = resolve(temp, 'media-app');
  mkdirSync(resolve(mediaApp, 'assets'), { recursive: true });
  writeFileSync(
    resolve(mediaApp, 'app.json'),
    JSON.stringify({ name: 'VideoGallery', app: { id: 'dev.exact.videogallery', name: 'VideoGallery' } }),
  );
  // Real synthetic valid media is generated in-page via MediaRecorder/Canvas or served as minimal WebM.
  // For deterministic offline headless Chrome playback without external codecs, also write an SVG poster.
  writeFileSync(
    resolve(mediaApp, 'assets/poster.svg'),
    '<svg xmlns="http://www.w3.org/2000/svg" width="160" height="90"><rect width="160" height="90" fill="#2468c0"/></svg>',
  );
  writeFileSync(
    resolve(mediaApp, 'app.contract'),
    `component App
  state slide = 0
  state paused = true
  state events = ""
  state lastErr = ""
  action nextSlide
    slide = (slide + 1) % 3
  action togglePlay
    paused = !paused
  action onPlay
    events = events + "play;"
  action onPause
    events = events + "pause;"
  action onErr(code: string)
    lastErr = code
  view
    column
      row
        button press=togglePlay testId="toggle"
          text (paused ? "Play" : "Pause")
        button press=nextSlide testId="next"
          text "Next"
      text \`slide:\${slide}|paused:\${paused}|events:\${events}|err:\${lastErr}\` testId="status"
      if slide == 0
        video src="/clip.webm" poster="assets/poster.svg" muted=true playsinline=true loop=true paused=paused play=onPlay pause=onPause error=onErr testId="v0" width=160 height=90
      if slide == 1
        box inert=true testId="inert-wrap"
          video src="/clip.webm" muted=true playsinline=true paused=false testId="v1-inert" width=160 height=90
      if slide == 2
        text "photo-slide" testId="photo"
`,
  );
  mediaSite = resolve(temp, 'media-site');
  buildWeb(mediaApp, mediaSite);

  // --- Fixture 2: App-owned native view & module (`modules/web/index.js` ABI 1) ---
  const nativeApp = resolve(temp, 'native-app');
  mkdirSync(resolve(nativeApp, 'modules/web'), { recursive: true });
  writeFileSync(
    resolve(nativeApp, 'app.json'),
    JSON.stringify({
      name: 'NativeMap',
      app: { id: 'dev.exact.nativemap', name: 'NativeMap' },
      modules: ['demo-map'],
      packages: ['local/hardware'],
    }),
  );
  writeFileSync(
    resolve(nativeApp, 'modules/web/index.js'),
    `export const abi = 1;
export const roster = { 'demo-map': {} };
const log = (globalThis.__nativeLog = []);
export function create(tag, el, propsJson, emit) {
  const props = JSON.parse(propsJson);
  log.push(['create', tag, props]);
  const label = el.appendChild(document.createElement('span'));
  label.textContent = props.city + '@' + props.level;
  const handle = { label, emit, destroyed: false };
  globalThis.__lastHandle = handle;
  emit(7, null); // load
  el.onclick = () => emit(8, 'pin:' + el.textContent); // message
  return handle;
}
export function setProps(handle, propsJson) {
  const props = JSON.parse(propsJson);
  log.push(['setProps', props]);
  handle.label.textContent = props.city + '@' + props.level;
}
export function destroy(handle) {
  handle.destroyed = true;
  log.push(['destroy']);
  // Attempt a post-destroy late event; host nonce must drop it.
  handle.emit(8, 'stale-after-destroy');
}
`,
  );
  const hardware = resolve(nativeApp, 'modules/hardware');
  mkdirSync(resolve(hardware, 'web'), { recursive: true });
  writeFileSync(
    resolve(hardware, 'web/index.mjs'),
    readFileSync(resolve(root, 'modules/packages/device/web/device.mjs')),
  );
  writeFileSync(
    resolve(hardware, 'module.contract'),
    `type DeviceInfo = {
  os: string,
  arch: string,
  logicalCpus: int,
}

module:
  async getInfo() -> DeviceInfo
`,
  );
  writeFileSync(
    resolve(nativeApp, 'app.contract'),
    `use getInfo, DeviceInfo from "local/hardware"

component App
  state platform = "Waiting"
  mutation info as shape DeviceInfo then display
  action inspect
    send info = getInfo()
  action display
    match info
      some(device)
        platform = device.os
      none
        platform = "Refused"
  state shown = true
  state zoom = 10
  state loads = 0
  state msg = ""
  action onLoad
    loads = loads + 1
  action onMsg(data: string)
    msg = data
  action zoomIn
    zoom = zoom + 1
  action toggleShown
    shown = !shown
  view
    column
      row
        button press=zoomIn testId="zoom"
          text "Zoom"
        button press=toggleShown testId="toggle"
          text "Toggle"
      text \`loads:\${loads}|msg:\${msg}|zoom:\${zoom}\` testId="state"
      button "Inspect" press=inspect testId="inspect"
      text (failed(info) ? "Refused" : platform) testId="platform"
      if shown
        demo-map city="sf" level=zoom load=onLoad message=onMsg width=240 height=120 testId="map"
`,
  );
  nativeSite = resolve(temp, 'native-site');
  buildWeb(nativeApp, nativeSite);

  // Start HTTP server serving both sites + a real WebM clip generated once via Chrome canvas.
  let webmBytes = new Uint8Array(0);
  server = Bun.serve({
    hostname: '127.0.0.1',
    port: 0,
    fetch(req) {
      const url = new URL(req.url);
      if (url.pathname === '/clip.webm') {
        return new Response(webmBytes, {
          headers: { 'Content-Type': 'video/webm', 'Accept-Ranges': 'bytes' },
        });
      }
      const prefix = ['/native/', '/changed/'].find(dir => url.pathname.startsWith(dir));
      const siteRoot = prefix ? nativeSite : mediaSite;
      const rel = prefix ? url.pathname.slice(prefix.length - 1) : url.pathname;
      const clean = rel === '/' ? 'index.html' : rel.replace(/^\/+/, '');
      const full = resolve(siteRoot, clean);
      try {
        if (prefix === '/changed/' && rel.startsWith('/exact-pkg/local/hardware/')) {
          return new Response('globalThis.replaced = true;\n' + readFileSync(full, 'utf8'), {
            headers: { 'Content-Type': MIME['.mjs'] },
          });
        }
        const bytes = readFileSync(full);
        return new Response(bytes, { headers: { 'Content-Type': MIME[extname(full)] || 'application/octet-stream' } });
      } catch {
        return new Response('not found', { status: 404 });
      }
    },
  });

  browser = await cdpBrowser();
  ({ sessionId: session } = await browser.page('about:blank'));
  await send('Emulation.setDeviceMetricsOverride', { width: 800, height: 600, deviceScaleFactor: 1, mobile: false });

  // Synthesize a valid 400ms VP8 WebM clip inside headless Chrome so <video>.play() genuinely plays frames.
  await openUrl(`http://127.0.0.1:${server.port}/`, 'true');
  const b64 = await evaluate(`(async () => {
    const c = document.createElement('canvas');
    c.width = 64; c.height = 64;
    const ctx = c.getContext('2d');
    const stream = c.captureStream(15);
    const rec = new MediaRecorder(stream, { mimeType: 'video/webm;codecs=vp8' });
    const chunks = [];
    rec.ondataavailable = e => { if (e.data.size) chunks.push(e.data); };
    const done = new Promise(r => { rec.onstop = r; });
    rec.start();
    for (let i = 0; i < 6; i++) {
      ctx.fillStyle = i % 2 ? '#e06020' : '#2468c0';
      ctx.fillRect(0, 0, 64, 64);
      await new Promise(r => setTimeout(r, 60));
    }
    rec.stop();
    await done;
    const buf = new Uint8Array(await new Blob(chunks, { type: 'video/webm' }).arrayBuffer());
    let s = '';
    for (let i = 0; i < buf.length; i++) s += String.fromCharCode(buf[i]);
    return btoa(s);
  })()`);
  webmBytes = Uint8Array.from(atob(b64), (ch) => ch.charCodeAt(0));
  expect(webmBytes.length).toBeGreaterThan(200);
}, 120000);

afterAll(async () => {
  await browser?.close();
  server?.stop();
  if (temp) rmSync(temp, { recursive: true, force: true });
});

test('web <video> plays, dispatches media events, and pauses cleanly across gallery transitions', async () => {
  await openUrl(`http://127.0.0.1:${server.port}/`, `!!document.querySelector('[data-testid="v0"]')`);

  // Initially paused=true, muted=true, poster rewritten to hashed asset URL.
  const initial = await evaluate(`(() => {
    const v = document.querySelector('[data-testid="v0"]');
    return { tag: v.localName, paused: v.paused, muted: v.muted, poster: v.getAttribute('poster') };
  })()`);
  expect(initial.tag).toBe('video');
  expect(initial.paused).toBe(true);
  expect(initial.muted).toBe(true);
  expect(initial.poster).toMatch(/^\/assets\/poster\.[0-9a-f]+\.svg$/);

  // Click Play -> video starts playing and fires play event into Contract state.
  await evaluate(`document.querySelector('[data-testid="toggle"]').click();`);
  await fixtureReady(
    { evaluate },
    'video playing',
    `(() => { const v = document.querySelector('[data-testid="v0"]'); return v && !v.paused && v.readyState >= 2; })()`,
  );
  await fixtureReady(
    { evaluate },
    'play event recorded',
    `document.querySelector('[data-testid="status"]').textContent.includes('play;')`,
  );

  // Keep a JS reference to the departing video element to assert mediaUnmount pauses it on slide transition.
  await evaluate(`window.__departedVideo = document.querySelector('[data-testid="v0"]');`);

  // Transition to slide 1 (an inert gallery slide with paused=false):
  // - departed v0 must be paused & detached
  // - inert slide's v1-inert must NOT play while inside an inert ancestor
  await evaluate(`document.querySelector('[data-testid="next"]').click();`);
  await fixtureReady(
    { evaluate },
    'slide 1 mounted',
    `!!document.querySelector('[data-testid="v1-inert"]')`,
  );
  await new Promise((r) => setTimeout(r, 120));
  const slide1 = await evaluate(`({
    departedPaused: window.__departedVideo.paused,
    departedConnected: window.__departedVideo.isConnected,
    inertPaused: document.querySelector('[data-testid="v1-inert"]').paused,
  })`);
  expect(slide1.departedPaused).toBe(true);
  expect(slide1.departedConnected).toBe(false);
  expect(slide1.inertPaused).toBe(true);

  // Transition to slide 2 (still photo) -> back to slide 0 (video resumes cleanly because paused=false).
  await evaluate(`document.querySelector('[data-testid="next"]').click();`);
  await fixtureReady({ evaluate }, 'slide 2 photo', `!!document.querySelector('[data-testid="photo"]')`);
  await evaluate(`document.querySelector('[data-testid="next"]').click();`);
  await fixtureReady(
    { evaluate },
    'slide 0 resumed',
    `(() => { const v = document.querySelector('[data-testid="v0"]'); return v && !v.paused && v.readyState >= 2; })()`,
  );

  // Explicit pause via Contract state pauses element and fires pause event.
  await evaluate(`document.querySelector('[data-testid="toggle"]').click();`);
  await fixtureReady(
    { evaluate },
    'video paused again',
    `document.querySelector('[data-testid="v0"]').paused && document.querySelector('[data-testid="status"]').textContent.includes('pause;')`,
  );
}, 60000);

test('the unchanged device adapter runs as an app-owned package beside a legacy widget', async () => {
  await openUrl(
    `http://127.0.0.1:${server.port}/native/`,
    `document.querySelector('[data-testid="map"]')?.textContent === 'sf@10'`,
  );
  await evaluate(`document.querySelector('[data-testid="inspect"]').click()`);
  await fixtureReady({ evaluate }, 'device info', `document.querySelector('[data-testid="platform"]').textContent === 'web'`);
  expect(await evaluate(`performance.getEntriesByType("resource").map(r => new URL(r.name).pathname)
    .filter(path => path.includes('/exact-pkg/'))`)).toEqual([
    expect.stringMatching(/\/exact-pkg\/local\/hardware\/[0-9a-f]{64}\.mjs$/),
  ]);
}, 60000);

test('a replaced provider never executes and the legacy widget stays interactive', async () => {
  await openUrl(
    `http://127.0.0.1:${server.port}/changed/`,
    `document.querySelector('[data-testid="map"]')?.textContent === 'sf@10'`,
  );
  await evaluate(`document.querySelector('[data-testid="inspect"]').click()`);
  await fixtureReady({ evaluate }, 'changed asset refused', `document.querySelector('[data-testid="platform"]').textContent === 'Refused'`);
  expect(await evaluate(`'replaced' in globalThis`)).toBe(false);
  await evaluate(`document.querySelector('[data-testid="zoom"]').click()`);
  await fixtureReady({ evaluate }, 'legacy after refusal', `document.querySelector('[data-testid="map"]').textContent === 'sf@11'`);
}, 60000);

test('web app-owned native view mounts, updates props, emits events, destroys cleanly, and drops stale events', async () => {
  await openUrl(
    `http://127.0.0.1:${server.port}/native/`,
    `document.querySelector('[data-testid="map"]')?.textContent === 'sf@10'`,
  );

  // Initial load event delivered into Contract state.
  await fixtureReady(
    { evaluate },
    'native load delivered',
    `document.querySelector('[data-testid="state"]').textContent === 'loads:1|msg:|zoom:10'`,
  );
  const tag = await evaluate(`document.querySelector('[data-testid="map"]').localName`);
  expect(tag).toBe('demo-map');

  // Reactive prop update triggers setProps without recreating instance.
  await evaluate(`document.querySelector('[data-testid="zoom"]').click();`);
  await fixtureReady(
    { evaluate },
    'native setProps applied',
    `document.querySelector('[data-testid="map"]').textContent === 'sf@11'`,
  );

  // Click custom element -> emits message event into Contract state.
  await evaluate(`document.querySelector('[data-testid="map"]').click();`);
  await fixtureReady(
    { evaluate },
    'native message delivered',
    `document.querySelector('[data-testid="state"]').textContent === 'loads:1|msg:pin:sf@11|zoom:11'`,
  );

  // Unmount via conditional region -> calls destroy() once and drops post-destroy late event!
  await evaluate(`document.querySelector('[data-testid="toggle"]').click();`);
  await fixtureReady({ evaluate }, 'native unmounted', `!document.querySelector('[data-testid="map"]')`);
  await new Promise((r) => setTimeout(r, 80));

  const afterUnmount = await evaluate(`({
    state: document.querySelector('[data-testid="state"]').textContent,
    log: globalThis.__nativeLog,
    destroyed: globalThis.__lastHandle?.destroyed,
  })`);
  expect(afterUnmount.destroyed).toBe(true);
  expect(afterUnmount.state).toBe('loads:1|msg:pin:sf@11|zoom:11');
  expect(afterUnmount.log.map((e) => e[0])).toEqual(['create', 'setProps', 'destroy']);
}, 60000);
