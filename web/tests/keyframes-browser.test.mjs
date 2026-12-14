import {expect, test} from 'bun:test';
import {copyFileSync, mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {resolve} from 'node:path';
import {suiteBrowser} from '../../tools/browser/launch.mjs';
import {webPublisher} from './support/browser.mjs';

const root = resolve(import.meta.dir, '../..');
const unused = 'keyframes unused:\n  to opacity=0\n';
const still = `keyframes fade:
  from opacity=0
  to opacity=1
component App:
  view:
    text "Static" testId="mark" animation="fade 1s linear both paused"
`;

test('the browser runs the document’s selected keyframes and changes animations on a press', async () => {
  const app = mkdtempSync(resolve(tmpdir(), 'exact-keyframes-'));
  let browser, server, site;
  try {
    copyFileSync(resolve(root, 'apps/hello/app.json'), resolve(app, 'app.json'));
    server = Bun.serve({hostname: '127.0.0.1', port: 0, fetch(request) {
      const path = new URL(request.url).pathname;
      return new Response(Bun.file(resolve(site, path === '/' ? 'index.html' : path.slice(1))));
    }});
    browser = await suiteBrowser();
    const live = readFileSync(resolve(root, 'contract/corpus/keyframes.contract'), 'utf8');
    for (const [name, source] of [['live', live], ['still', still]]) {
      writeFileSync(resolve(app, 'app.contract'), unused + source);
      for (const dev of [false, true]) {
        site = resolve(app, name + (dev ? '-dev' : '-release'));
        const result = Bun.spawnSync([webPublisher(process.env.EXACT_BIN), '--static-web', 'build',
          app, '--out', site, ...(dev ? ['--dev'] : [])], {cwd: root});
        expect(result.exitCode, result.stdout.toString() + result.stderr.toString()).toBe(0);
        const page = await browser.newPage();
        try {
          await page.goto(server.url.href);
          const mark = page.getByTestId('mark');
          const names = await page.evaluate(() => Array.from(document.styleSheets)
            .flatMap(sheet => Array.from(sheet.cssRules))
            .filter(rule => rule instanceof CSSKeyframesRule).map(rule => rule.name));
          if (name === 'still') {
            expect(names).toEqual(['fade']);
            if (!dev) expect(await page.locator('script').count()).toBe(0);
            const opacity = await mark.evaluate(el => {
              const animation = el.getAnimations()[0];
              animation.currentTime = 500;
              return Number(getComputedStyle(el).opacity);
            });
            expect(opacity).toBeCloseTo(0.5);
          } else {
            expect(names.sort()).toEqual(['appear', 'breathe']);
            const animations = () => mark.evaluate(el => el.getAnimations().map(a => a.animationName));
            expect(await animations()).toEqual(['breathe']);
            await page.getByTestId('toggle').click();
            expect(await animations()).toEqual([]);
            await page.getByTestId('toggle').click();
            expect(await animations()).toEqual(['breathe']);
            expect(await page.getByTestId('added').evaluate(el => getComputedStyle(el).animationName)).toBe('appear');
          }
        } finally { await page.close(); }
      }
    }
  } finally {
    await browser?.close();
    server?.stop(true);
    rmSync(app, {recursive: true, force: true});
  }
}, 30000);
