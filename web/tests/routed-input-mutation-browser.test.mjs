import {expect, test} from 'bun:test';
import {copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {suiteBrowser} from '../../tools/browser/launch.mjs';
import {webPublisher} from './support/browser.mjs';

test('each mounted route supplies its captured ID and the edited value to a mutation', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'exact-routed-edit-'));
  let browser;
  try {
    const app = join(dir, 'app');
    mkdirSync(app);
    copyFileSync(new URL('./routes/captured-input-mutation.contract', import.meta.url), join(app, 'app.contract'));
    writeFileSync(join(app, 'app.json'), JSON.stringify({name:'Edits', app:{id:'dev.exact.edits', name:'Edits'}}));
    browser = await suiteBrowser();
    for (const flags of [[], ['--dev']]) {
      const out = join(dir, flags.length ? 'development' : 'release');
      const built = Bun.spawnSync([webPublisher(process.env.EXACT_WEB_PUBLISHER), '--static-web', 'build', app, ...flags, '--out', out, '--json']);
      expect(built.exitCode, built.stdout.toString() + built.stderr.toString()).toBe(0);
      const page = await browser.newPage();
      try {
        page.setDefaultTimeout(5000);
        await page.route('https://app.test/**', route => {
          const path = new URL(route.request().url()).pathname;
          return route.fulfill({path:join(out, path === '/' ? 'index.html' : path)});
        });
        await page.route('https://tabs.example/**', route => route.fulfill({json:route.request().postDataJSON()}));
        await page.goto('https://app.test/');
        for (const [id, title] of [['a', 'First'], ['b', 'Second']]) {
          await page.getByRole('button', {name:'Product ' + id.toUpperCase()}).click();
          const [request] = await Promise.all([
            page.waitForRequest(req => req.method() === 'PATCH'),
            page.getByRole('textbox', {name:'Rename'}).fill(title),
          ]);
          expect(new URL(request.url()).pathname).toBe('/products/' + id);
          expect(request.postDataJSON()).toEqual({id, title});
          expect(await page.getByTestId('last').textContent()).toBe(id + ':' + title);
        }
      } finally {
        await page.close();
      }
    }
  } finally {
    await browser?.close();
    rmSync(dir, {recursive:true, force:true});
  }
}, 45000);
