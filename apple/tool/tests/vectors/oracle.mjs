// Chrome SVG raster oracle for native vector pixel checks.
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { resolve } from 'node:path';
import { cdpBrowser } from '../../../../tools/browser/launch.mjs';
import { tool } from '../../../../tools/browser/paths.mjs';

const root = resolve(import.meta.dir, '../../../..');

// Antialiasing tolerance: a pixel differs when a channel is off by more than
// 64 of 255; a cell passes when at most 1% of its pixels differ and its mean
// channel difference is at most 4.
export const pixelTolerance = { channel: 64, fraction: 0.01, mean: 4 };

export function publishWeb(appDir, outDir) {
  const exact = tool(root, 'exact', ['-p', 'exact-cli', '--bins']);
  const run = spawnSync(exact, ['--static-web', 'build', resolve(root, appDir), '--out', resolve(outDir)], {
    cwd: root,
    encoding: 'utf8',
    maxBuffer: 1 << 28,
  });
  if (run.status) throw Error(`exact --static-web build ${appDir}: ${run.stdout}${run.stderr}`);
}

export function corpusRecords(appDir) {
  if (process.env.EXACT_VECTOR_SITES) return vectorSites(readFileSync(process.env.EXACT_VECTOR_SITES, 'utf8'), appDir);
  const run = spawnSync(
    'cargo',
    ['test', '-q', '-p', 'exact-vector', '--test', 'lowering', 'dump_app_vector_sites', '--', '--ignored', '--nocapture'],
    {
      cwd: root,
      env: { ...process.env, EXACT_VECTOR_APP: resolve(root, appDir) },
      encoding: 'utf8',
      maxBuffer: 1 << 28,
    },
  );
  if (run.status) throw Error(`dump_app_vector_sites ${appDir}: ${run.stdout}${run.stderr}`);
  return vectorSites(run.stdout, appDir);
}

function vectorSites(output, appDir) {
  const line = output.split('\n').find((l) => l.startsWith('VECTOR_SITES_JSON:'));
  if (!line) throw Error(`missing VECTOR_SITES_JSON output for ${appDir}`);
  return JSON.parse(line.slice('VECTOR_SITES_JSON:'.length));
}

export async function openCorpus() {
  const out = mkdtempSync(resolve(tmpdir(), 'exact-vectors-'));
  publishWeb('vector/tests/corpus', resolve(out, 'web'));
  const html = readFileSync(resolve(out, 'web/index.html'), 'utf8').replace(
    '</head>',
    '<style>:root{color-scheme:light dark;background:light-dark(#fff,#000)}body{background:light-dark(#fff,#000)}</style></head>',
  );
  const server = Bun.serve({ port: 0, fetch: () => new Response(html, { headers: { 'Content-Type': 'text/html' } }) });
  const browser = await cdpBrowser();
  const { sessionId } = await browser.page('about:blank');
  const send = (method, params = {}) => browser.cdp.send(method, params, sessionId, 300000);
  const evaluate = async (expression) => {
    const r = await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
    if (r.exceptionDetails) throw Error(JSON.stringify(r.exceptionDetails));
    return r.result.value;
  };
  const page = {
    send,
    evaluate,
    async scale(deviceScaleFactor, dark) {
      await send('Emulation.setDeviceMetricsOverride', { width: 400, height: 900, deviceScaleFactor, mobile: false });
      await send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: dark ? 'dark' : 'light' }] });
      await send('Page.navigate', { url: `http://localhost:${server.port}/` });
      for (let i = 0; i < 500; i++) {
        if (await evaluate(`document.readyState==='complete'&&!!document.querySelector('[data-testid]')`).catch(() => false)) return;
        await Bun.sleep(10);
      }
      throw Error('the corpus page did not load');
    },
    async close() {
      await browser.close();
      server.stop(true);
      rmSync(out, { recursive: true, force: true });
    },
  };
  await page.scale(1, false);
  return page;
}

export async function raster(page, testId) {
  const r = await page.evaluate(
    `(() => { const b = document.querySelector('[data-testid="${testId}"]').getBoundingClientRect(); return [b.left + scrollX, b.top + scrollY, b.width, b.height]; })()`,
  );
  const shot = await page.send('Page.captureScreenshot', {
    format: 'png',
    captureBeyondViewport: true,
    clip: { x: r[0], y: r[1], width: r[2], height: r[3], scale: 1 },
  });
  return Buffer.from(shot.data, 'base64');
}
