import { expect, test } from 'bun:test';
import { join } from 'node:path';
import { suiteBrowser } from '../../../tools/browser/launch.mjs';
import { interceptPublication, openRoutedSample, serve } from './support.mjs';

const publication = process.env.EXACT_CALTRAIN_SITE;
const rootScheme = page => page.locator('html').evaluate(root => getComputedStyle(root).colorScheme);
const boardColor = page => page.getByTestId('board-north').evaluate(board => getComputedStyle(board).backgroundColor);

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} applies and restores Caltrain's scheme from the browser`, async () => {
    const site = serve(join(publication, mode));
    const browser = await suiteBrowser();
    try {
      const page = await browser.newPage({colorScheme: 'light'});
      const errors = [];
      page.on('pageerror', error => errors.push(error.message));
      await page.addInitScript(() => {
        const mark = () => {
          if (document.querySelector('[data-testid="board-north"]')) {
            globalThis.firstScheme = getComputedStyle(document.documentElement).colorScheme;
          } else {
            requestAnimationFrame(mark);
          }
        };
        requestAnimationFrame(mark);
      });
      await page.goto(site.url.href);
      const light = await boardColor(page);
      await page.getByTestId('scheme-dark').click();
      expect(await rootScheme(page)).toBe('dark');
      const dark = await boardColor(page);
      expect(dark).not.toBe(light);
      await page.getByTestId('change-station').click();
      await page.getByTestId('station-paloalto').first().click();
      expect(await boardColor(page)).toBe(dark);
      await page.reload();
      await page.waitForFunction(() => globalThis.firstScheme !== undefined);
      expect(await page.evaluate(() => globalThis.firstScheme)).toBe('dark');
      expect(await boardColor(page)).toBe(dark);
      await page.getByTestId('scheme-light').click();
      expect(await rootScheme(page)).toBe('light');
      expect(await boardColor(page)).toBe(light);
      expect(errors).toEqual([]);
    } finally {
      await browser.close();
      site.stop(true);
    }
  }, 15_000);
}


function countCookies() {
  const native = Object.getOwnPropertyDescriptor(Document.prototype, 'cookie');
  globalThis.cookieWrites = 0;
  Object.defineProperty(Document.prototype, 'cookie', {
    ...native,
    set(value) {
      globalThis.cookieWrites++;
      native.set.call(this, value);
    },
  });
  globalThis.pressAndCount = id => {
    const start = performance.now();
    document.querySelector(`[data-testid="${id}"]`).click();
    return {writes: globalThis.cookieWrites, ms: performance.now() - start};
  };
}

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} keeps scheme effects inside acceptance at two sizes`, async () => {
    const browser = await suiteBrowser();
    try {
      const selections = ['scheme', 'scheme-viewport'].flatMap(kind => [8, 64].map(rows => [kind, rows]));
      for (const [kind, rows] of selections) {
        const site = serve(join(publication, `${kind}-${mode}-${rows}`));
        try {
          for (const seeded of [false, true]) {
            const page = await browser.newPage({colorScheme: 'light'});
            try {
              await page.addInitScript(countCookies);
              if (seeded) await interceptPublication(page, site.url.href,
                'schemeNext=value;', 'schemeNext=value;releaseScheme();');
              const errors = [];
              page.on('pageerror', error => errors.push(error.message));
              await page.goto(site.url.href);
              expect(await page.getByTestId('retained').count()).toBe(rows);
              const refused = await page.evaluate(() => globalThis.pressAndCount('refuse'));
              expect(await page.getByTestId('result').textContent()).toBe('0');
              expect(refused.writes).toBe(seeded ? 1 : 0);
              expect(await rootScheme(page)).toBe(seeded ? 'dark' : 'light dark');
              const dark = await page.evaluate(() => globalThis.pressAndCount('dark'));
              expect(dark.writes).toBe(1);
              expect(await rootScheme(page)).toBe('dark');
              const repeated = await page.evaluate(() => globalThis.pressAndCount('dark'));
              expect(repeated.writes).toBe(1);
              const system = await page.evaluate(() => globalThis.pressAndCount('system'));
              expect(system.writes).toBe(2);
              expect(await rootScheme(page)).toBe('light dark');
              expect(errors).toEqual([]);
              console.log(JSON.stringify({mode, kind, rows, seeded, refused, dark, repeated, system}));
            } finally {
              await page.context().close();
            }
          }
        } finally {
          site.stop(true);
        }
      }
    } finally {
      await browser.close();
    }
  }, 15_000);
}

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} keeps the scheme when timer or request dispatch throws`, async () => {
    const site = serve(join(publication, `scheme-late-${mode}-8`));
    const browser = await suiteBrowser();
    try {
      const failures = [];
      for (const path of ['timer', 'request', 'scan', 'schedule']) {
        const dispatch = path === 'timer' ? 'timer' : 'request';
        for (const throws of path === dispatch ? [true, false] : [true]) {
          const page = await browser.newPage();
          try {
            let requests = 0;
            await page.route('https://sample.example/value', route => {
              requests++;
              return route.fulfill({json: [{value: 'Received'}], headers: {'access-control-allow-origin': '*'}});
            });
            if (throws) await page.addInitScript(path => {
              self.dispatchAttempts = 0;
              const reject = () => {
                self.dispatchAttempts++;
                throw Error('Dispatch refused');
              };
              if (path === 'timer') self.exactClock = {now: () => 0, clear() {}, set: reject};
              else if (path === 'request') self.fetch = reject;
              else self.refuseDispatch = () => { if (self.armRefusal) reject(); };
            }, path);
            if (path === 'scan' || path === 'schedule') {
              const anchor = path === 'scan' ? 'scan(true);' : 'schedule();tick(timing);';
              await interceptPublication(page, site.url.href, anchor, 'self.refuseDispatch();' + anchor);
            }
            await page.goto(site.url.href);
            await page.evaluate(() => { self.armRefusal = true; });
            await page.getByTestId(dispatch).click();
            if (throws) {
              expect(await page.evaluate(() => dispatchAttempts)).toBe(1);
              const actual = [await rootScheme(page), (await page.context().cookies()).length];
              if (actual[0] !== 'light dark' || actual[1] !== 0) failures.push([path, ...actual]);
            } else {
              await page.waitForFunction(path => document.querySelector(path === 'timer'
                ? '[data-testid=beats]' : '[data-testid=reply]').textContent === '1', path);
              expect(await rootScheme(page)).toBe('dark');
              expect((await page.context().cookies()).length).toBe(1);
              expect(requests).toBe(path === 'request' ? 1 : 0);
            }
          } finally {
            await page.context().close();
          }
        }
      }
      expect(failures).toEqual([]);
    } finally {
      await browser.close();
      site.stop(true);
    }
  }, 15_000);
}

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} keeps the scheme cookie at the app path and checks its whole value`, async () => {
    const app = join(publication, `scheme-scope-${mode}-8`);
    const browser = await suiteBrowser();
    try {
      const page = await browser.newPage({colorScheme: 'light'});
      await page.route('**://scheme.example/**', route => {
        const pathname = new URL(route.request().url()).pathname;
        const file = {'/app': 'app/index.html', '/app/detail': 'app/detail/index.html'}[pathname];
        return route.fulfill(file ? {path: join(app, file), contentType: 'text/html'}
          : {body: route.request().headers().cookie ?? '', contentType: 'text/plain'});
      });
      const origin = 'https://scheme.example';
      await page.goto(origin + '/app');
      await page.getByTestId('dark').click();
      const [cookie] = await page.context().cookies();
      const scoped = [cookie.path, cookie.secure];
      await page.goto(origin + '/app/detail');
      expect(await rootScheme(page)).toBe('dark');
      await page.goto(origin + '/app/admin');
      expect(await page.locator('body').textContent()).toBe(cookie.name + '=dark');
      await page.goto(origin + '/sibling');
      const sibling = await page.locator('body').textContent();
      await page.goto('http://scheme.example/app/echo');
      const plain = await page.locator('body').textContent();

      await page.context().clearCookies();
      await page.context().addCookies([{name: cookie.name, value: 'dark=extra',
        domain: 'scheme.example', path: '/app', secure: true}]);
      await page.goto(origin + '/app');
      expect([scoped, sibling, plain, await rootScheme(page)]).toEqual([['/app', true], '', '', 'light dark']);
    } finally {
      await browser.close();
    }
  }, 15_000);
}

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} scopes a route-less scheme to its publication directory and removes it for system`, async () => {
    const app = join(publication, `scheme-only-${mode}-8`, 'index.html');
    const browser = await suiteBrowser();
    try {
      const page = await browser.newPage({colorScheme: 'light'});
      await page.route('https://scheme.example/**', route => {
        const pathname = new URL(route.request().url()).pathname;
        return route.fulfill(['/tools/rail/', '/tools/rail/index.html'].includes(pathname)
          ? {path: app, contentType: 'text/html'}
          : {body: route.request().headers().cookie ?? '', contentType: 'text/plain'});
      });
      const base = 'https://scheme.example';
      await page.goto(base + '/tools/rail/index.html');
      await page.getByTestId('dark').click();
      const [cookie] = await page.context().cookies();
      await page.goto(base + '/tools/rail/subpath');
      expect(await page.locator('body').textContent()).toBe(cookie.name + '=dark');
      await page.goto(base + '/tools/rail-yard/');
      const neighbour = await page.locator('body').textContent();
      await page.goto(base + '/tools/rail/');
      expect(await rootScheme(page)).toBe('dark');
      await page.getByTestId('system').click();
      expect(await rootScheme(page)).toBe('light dark');
      const kept = (await page.context().cookies()).map(cookie => cookie.value);
      expect([cookie.path, neighbour, kept]).toEqual(['/tools/rail', '', []]);
      await page.reload();
      expect(await rootScheme(page)).toBe('light dark');
      await page.context().addCookies([{name: cookie.name, value: 'system',
        domain: cookie.domain, path: cookie.path, secure: cookie.secure}]);
      await page.reload();
      await page.getByTestId('system').click();
      expect(await page.context().cookies()).toEqual([]);
    } finally {
      await browser.close();
    }
  }, 15_000);
}

test.skipIf(!publication)('scheme-only publication keeps request transport and the continuation off the first document', async () => {
  const only = join(publication, 'scheme-only-release-8');
  const app = join(publication, 'scheme-scope-release-8');
  const oneButton = await Bun.file(join(only, 'index.html')).text();
  const first = await Bun.file(join(app, 'app/index.html')).text();
  const browser = await suiteBrowser();
  try {
    const page = await browser.newPage({colorScheme: 'light'});
    await page.route('https://scheme.example/**', route => {
      const path = new URL(route.request().url()).pathname;
      if (path === '/app' || path === '/app/detail') {
        return route.fulfill({path: join(app, path, 'index.html'), contentType: 'text/html'});
      }
      if (path.startsWith('/regions/')) {
        return route.fulfill({path: join(app, path), contentType: 'text/javascript'});
      }
      return route.fulfill({status: 404});
    });
    const chunks = await openRoutedSample(page, 'https://scheme.example/app', 'release');
    await page.getByTestId('dark').click();
    expect(await rootScheme(page)).toBe('dark');
    expect(chunks).toHaveLength(0);
    await page.getByTestId('detail').click();
    await page.waitForURL('**/app/detail');
    expect(await rootScheme(page)).toBe('dark');
    expect({
      transport: oneButton.includes('function carry('),
      decoding: oneButton.includes('function decodeReply('),
      scheduler: oneButton.includes('function schedule('),
      fullSession: first.includes('function routeCommit('),
      loadedContinuation: chunks.length > 0,
    }).toEqual({transport: false, decoding: false, scheduler: false, fullSession: false, loadedContinuation: true});
  } finally {
    await browser.close();
  }
}, 15_000);

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} publishes dialog focus actions only after the outer turn accepts`, async () => {
    const browser = await suiteBrowser();
    try {
      for (const rows of [8, 64]) {
        const site = serve(join(publication, `scheme-late-${mode}-${rows}`));
        try {
          for (const [refused, seeded] of [['outer', false], ['focus', false], [null, false], ['outer', true]]) {
            const page = await browser.newPage();
            try {
              await page.addInitScript(countCookies);
              if (refused) await page.addInitScript(refused => {
                self.timerArms = [];
                self.exactClock = {
                  now: () => 0,
                  clear() {},
                  set() {
                    // The outer action only opens the dialog. The focus action also paints its count.
                    const arm = document.querySelector('[data-testid=focused]').textContent === '0'
                      ? 'outer' : 'focus';
                    self.timerArms.push(arm);
                    if (arm === refused) throw Error(`Refused ${arm} timer arm`);
                    return 1;
                  },
                };
              }, refused);
              const errors = [];
              page.on('pageerror', error => errors.push(error.message));
              if (seeded) await interceptPublication(page, site.url.href,
                'if(dialogBusy){dialogBusy.push(body);return;}',
                'if(dialogBusy){queueMicrotask(()=>turn(body));return;}');
              await page.goto(site.url.href);
              expect(await page.getByTestId('retained').count()).toBe(rows);
              const outcome = await page.evaluate(async () => {
                document.querySelector('[data-testid=open-dialog]').focus();
                const {ms} = self.pressAndCount('open-dialog');
                await new Promise(requestAnimationFrame);
                return {
                  ms, writes: self.cookieWrites, arms: self.timerArms,
                  focused: document.querySelector('[data-testid=focused]').textContent,
                  active: document.activeElement.dataset.testid,
                  open: document.querySelector('dialog').open,
                  scheme: getComputedStyle(document.documentElement).colorScheme,
                };
              });
              console.log(JSON.stringify({mode, rows, refused, seeded, ...outcome}));
              const rolledBack = refused === 'outer';
              expect(outcome.open).toBe(!rolledBack);
              expect(outcome.active).toBe(rolledBack ? 'open-dialog' : 'dialog-input');
              // A focus timer can refuse after the focus count paints. Paint recovery has its own awaited case.
              if (refused !== 'focus') expect(outcome.focused).toBe(rolledBack && !seeded ? '0' : '1');
              expect(outcome.scheme).toBe(rolledBack ? 'light dark' : 'dark');
              expect(outcome.writes).toBe(rolledBack ? 0 : 1);
              expect((await page.context().cookies()).map(cookie => cookie.value)).toEqual(rolledBack ? [] : ['dark']);
              if (refused) expect(outcome.arms).toEqual(rolledBack ? ['outer'] : ['outer', 'focus']);
              else await page.waitForFunction(() => document.querySelector('[data-testid=beats]').textContent === '1');
              expect(errors).toEqual([]);
            } finally {
              await page.context().close();
            }
          }
        } finally {
          site.stop(true);
        }
      }
    } finally {
      await browser.close();
    }
  }, 15_000);
}
