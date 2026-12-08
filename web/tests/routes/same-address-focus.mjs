import assert from 'node:assert/strict';
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { tool } from '../../../tools/browser/paths.mjs';
import { site } from '../routed-turn-differential/browser.mjs';

const root = resolve(import.meta.dir, '../../..');
const source = readsQuery => `routes nav
  tab home "/"
component Screen
  action pushRoot
    nav = push(nav, "/")
  action replaceVisit
    nav = push(back(nav), "/")
  action goRoot
    nav = go(nav, "/")
  view
    main testId="pane"
      text ${readsQuery ? 'searchParam(top(nav), "q")' : '(searchParam(top(nav), "q") == "legacy" ? "Legacy" : "Current")'} testId="query"
      button press=pushRoot testId="push"
        text "Push root"
      button press=replaceVisit testId="new-visit"
        text "Push a new visit"
      button press=goRoot testId="go"
        text "Go to root"
`;

export function sameAddressFocusTests({test, tab, afterAll}) {
  let temp, host, publisher;
  afterAll(() => {
    host?.close();
    if (temp) rmSync(temp, {recursive:true, force:true});
  });
  for (const mode of ['release', 'development']) {
    test(`same-address focus lands on a new visit after reload (${mode})`, async () => {
      temp ??= mkdtempSync(join(tmpdir(), 'exact-same-address-focus-'));
      host ??= site(temp);
      publisher ??= tool(root, 'exact', ['-p', 'exact-cli', '--bin', 'exact']);
      for (const [revision, readsQuery] of [['before', true], ['after', false]]) {
        const app = join(temp, revision);
        mkdirSync(app, {recursive:true});
        writeFileSync(join(app, 'app.json'), readFileSync(join(root, 'apps/hello/app.json'), 'utf8').replace('  "contractEdition": "slate-1",\n', ''));
        writeFileSync(join(app, 'app.contract'), source(readsQuery));
        const args = ['--static-web', 'build', app, '--out', join(temp, 'sites', revision, mode)];
        if (mode === 'development') args.push('--dev');
        const result = Bun.spawnSync([publisher, ...args], {cwd:root});
        assert.equal(result.exitCode, 0, result.stdout.toString() + result.stderr.toString());
      }

      const served = host.open({fixture:'before', mode, entry:'/?q=old'});
      const page = await tab();
      try {
        const click = async id => {
          await page.evaluate(`document.querySelector('[data-testid=${id}]').click()`);
          await page.evaluate('new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))');
        };
        const stack = () => page.evaluate('navigation.currentEntry.getState().router.stack.map(v => [v[0], v[2]])');
        const query = () => page.evaluate("document.querySelector('[data-testid=query]').textContent");
        await page.navigate(served.url);
        assert.equal(await query(), 'old');
        await click('push');
        assert.deepEqual(await stack(), [[0, '/?q=old'], [1, '/']]);

        served.publish('after');
        await page.reload();
        assert.equal(await query(), 'Current');
        assert.deepEqual(await stack(), [[0, '/?q=old'], [1, '/']]);
        assert.equal(await page.evaluate('document.activeElement.tagName'), 'BODY');
        await click('new-visit');
        assert.deepEqual(await stack(), [[0, '/?q=old'], [2, '/']]);
        assert.equal(await page.evaluate('location.pathname + location.search'), '/');
        const focus = await page.evaluate('document.activeElement.dataset.testid ?? document.activeElement.tagName');

        await page.evaluate(`{
          const update = navigation.updateCurrentEntry.bind(navigation);
          window.historyUpdates = 0;
          navigation.updateCurrentEntry = options => { update(options); historyUpdates++; };
        }`);
        await click('go');
        assert.deepEqual(await stack(), [[0, '/?q=old'], [2, '/']]);
        assert.deepEqual(page.errors(), []);
        assert.deepEqual(host.failures, []);
        const receipt = await page.evaluate('({path:navigation.currentEntry.getState().focus ?? null, updates:historyUpdates})');
        assert.deepEqual({focus, ...receipt}, {focus:'pane', path:['n0'], updates:2});
      } finally {
        served.close();
        await page.close();
      }
    }, 120_000);
  }
}
