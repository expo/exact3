import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { runner } from '../routed-turn-differential/run.mjs';
import { documentFor } from '../routes-publication.mjs';
import { once } from '../support/differential.mjs';
import { fixtureReady } from '../support/browser.mjs';
import { suiteBrowser } from '../../../tools/browser/launch.mjs';

const home = '/', middle = '/items/b', end = '/items/c';
const changes = ['removedRoute', 'reorderedRoutes'];
const rootChanges = ['addedSlot', 'removedSlot'];
const button = id => `document.querySelector('[data-testid="${id}"]')`;
const click = (page, id) => page.evaluate(button(id) + '.click()');
const frames = page => page.evaluate('new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))');
const read = page => page.evaluate(`(() => {
  const {scope, router, focus, scroll, kept} = navigation.currentEntry.getState();
  return {scope, stack:router.stack.map(v=>v[2]), id:router.stack.at(-1)[0], next: router.next, focus:!!focus, scroll:!!scroll, kept: kept!==undefined,
    index:navigation.currentEntry.index, path:location.pathname, active: document.activeElement.dataset.testid ?? null,
    view: ${button('route')}.textContent, value:+${button('value')}.textContent, position:${button('scroller')}.scrollTop};
})()`);

export function publicationScopeTests({ test, tab, afterAll }) {
  let work, ready;
  async function publish() {
    work = await mkdtemp(join(tmpdir(), 'exact-publication-scope-'));
    let base = once(readFileSync(new URL('./history-commits-scalar.contract', import.meta.url), 'utf8'),
      '      button press=increment testId="increment":\n        text "Increment"',
      '      column height=40 overflow-y="auto" testId="scroller":\n        button press=increment testId="increment":\n          text "Increment"\n        column height=600 min-height=600 flex-shrink=0:\n          text "Scroll"');
    base = once(base, '  view:\n', `  action openMiddle:
    nav = open(nav, "/items/b")
  action openEnd:
    nav = open(nav, "/items/c")
  view:
`);
    base = once(base, '        text "Return to C"', `        text "Return to C"
      button press=openMiddle testId="open-middle":
        text "Open middle"
      button press=openEnd testId="open-end":
        text "Open end"`);
    const extraRoutes = '    spare "/spare"\n    unused "/unused"';
    base = once(base, '    item "/items/:id"', '    item "/items/:id"\n' + extraRoutes);
    const tall = base + '      column width=2200 min-width=2200 height=2200 min-height=2200 flex-shrink=0:\n        text "Window extent"\n';
    const windowOnly = once(tall, 'height=40 overflow-y="auto" testId="scroller"', 'testId="scroller"');
    const incompatible = source => once(source, '    item "/items/:id"', '    item "/items/:id"\n    added "/added"');
    const cases = {
      first: base,
      rebuilt: base,
      renamed: base.replace(/\bnav\b/g, "routing"),
      edited: once(base, 'text "Increment"', 'text "!state.scope.startsWith(scopeKey)"'),
      foreign: incompatible(base),
      pop: once(once(base, '  view:\n    column:\n', '  action follow(url: string):\n    nav = go(nav, url)\n  view:\n    column navigationKey=`${top(nav).id}` navigate=follow:\n'),
        '        text "Open end"', '        text "Open end"\n      link href="/items/b" testId="link-middle":\n        text "Follow middle"'),
      removedRoute: once(base, '\n    unused "/unused"', ''),
      reorderedRoutes: once(base, extraRoutes, extraRoutes.split('\n').reverse().join('\n')),
      addedSlot: once(once(base, '  state count = 0', '  state count = 0\n  state spareValue = 0'),
        '      text label testId="marker"', '      text label testId="marker"\n      text `${spareValue}`'),
      insertedScroller: once(base, '      column height=40 overflow-y="auto" testId="scroller":',
        '      column height=40 overflow-y="auto" testId="inserted-scroller":\n' +
        '        column height=600 min-height=600 flex-shrink=0:\n          text "Inserted"\n' +
        '      column height=40 overflow-y="auto" testId="scroller":'),
      removedSlot: once(once(base, '  state label = "plain string"\n', ''), '      text label testId="marker"\n', ''),
      tall,
      tallForeign: incompatible(tall),
      windowOnly,
      windowForeign: incompatible(windowOnly),
    };
    await runner(work, Object.entries(cases).map(([id, source]) => ({ id, source, entries: [home, middle, end] })));
  }
  afterAll(async () => { if (work) await rm(work, { recursive: true, force: true }); });
  function serve(selection) {
    return Bun.serve({ hostname:'127.0.0.1', port:0, fetch(request) {
      const dir = join(work, 'sites', ...selection());
      const { pathname, search } = new URL(request.url);
      if (pathname === '/outside') return new Response('<p>Outside</p>', {headers:{'content-type':'text/html'}});
      if (pathname.startsWith('/regions/')) return new Response(Bun.file(join(dir, pathname)), {headers:{'content-type':'text/javascript'}});
      if (pathname === '/favicon.ico') return new Response(null, {status:204});
      const row = documentFor(JSON.parse(readFileSync(join(dir, 'routes.json'))), pathname+search);
      const file = Bun.file(join(dir, row.document));
      const variant = selection()[0];
      const windowSeed = process.env.EXACT_ROUTE_WINDOW_SEED === '1' && variant === 'tallForeign';
      const renameSeed = process.env.EXACT_ROUTE_SCHEMA_SEED === '1' && variant === 'renamed';
      const reloadSeed = process.env.EXACT_ROUTE_RELOAD_SEED === '1' && variant === 'first';
      const scopeSeed = process.env.EXACT_ROUTE_SCOPE_SEED === '1' && changes.includes(variant);
      const body = windowSeed
        ? once(readFileSync(file.name, 'utf8'), "routeScrollRestore(!published&&!foreign)", "routeScrollRestore(!published)")
        : scopeSeed ? once(readFileSync(file.name, 'utf8'), "typeof state.scope==='string'&&state.scope.startsWith(scopeKey)", "typeof state.scope==='string'")
        : renameSeed ? once(readFileSync(file.name, 'utf8'), /const scopeKey="[0-9a-f]{16}";/, 'const scopeKey="renamed-router-scope";')
        : reloadSeed ? once(readFileSync(file.name, 'utf8'), 'if(start.scope){', "if(start.scope&&performance.getEntriesByType('navigation')[0].type!=='reload'){") : file;
      return new Response(body, {status:row.status??200,headers:{'content-type':'text/html','cache-control':'no-store'}});
    }});
  }
  async function at(page, path) {
    await fixtureReady(page, 'route view and URL settle at '+path,
      `location.pathname===${JSON.stringify(path)}&&${button('route')}?.textContent===location.pathname`);
    await frames(page);
    return read(page);
  }
  for (const mode of ['development', 'release']) {
    for (const engine of ['chromium', 'firefox', 'webkit']) for (const scroller of [true,false]) {
      test(`foreign route reload settles at the cold window offset/${engine}/${mode}${scroller ? "":"/window-only"}`, async () => {
        await (ready ??= publish());
        let publication = scroller ? 'tall' : 'windowOnly';
        const server = serve(() => [publication, mode]), browser = await suiteBrowser(engine);
        const context = await browser.newContext({viewport:{width:600,height:500}});
        const page = await context.newPage(), cold = await context.newPage(), errors = [];
        for (const p of [page, cold]) p.on('pageerror', error => errors.push(error.message));
        const offsets = p => p.evaluate(async selector => {
          await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
          return [scrollX, scrollY, document.querySelector(selector).scrollTop];
        }, '[data-testid="scroller"]');
        try {
          const url = server.url.origin + end;
          await page.goto(url);
          await page.getByTestId('increment').click();
          const scope = await page.evaluate(() => navigation.currentEntry.getState().scope);
          await page.evaluate(() => {
            document.querySelector('[data-testid="scroller"]').scrollTop = 120;
            scrollTo(95, 330);
          });
          assert.deepEqual(await offsets(page), [95,330,scroller ? 120 : 0], 'the old page accepts both positions');
          publication = scroller ? 'tallForeign' : 'windowForeign';
          await page.reload({waitUntil:'load'});
          await cold.goto(url, {waitUntil:'load'});
          assert.notEqual(await page.evaluate(() => navigation.currentEntry.getState().scope), scope);
          const actual = await offsets(page), direct = await offsets(cold);
          assert.deepEqual(direct, [0,0,0], 'the direct cold open is at origin');
          console.info('ROUTE_WINDOW_RELOAD', JSON.stringify({engine,mode,scroller,actual,direct}));
          if (!scroller && engine !== 'webkit' && actual.some((value,i) => value !== direct[i]))
            assert.deepEqual(actual, [95,330,0], 'window-only browser restoration retains the previous offset');
          assert.deepEqual(actual, direct, 'foreign reload restores the cold window and element positions');
          assert.deepEqual(errors, []);
        } finally {
          await browser.close();
          server.stop(true);
        }
      }, 180_000);
    }

    function publicationTest(name, check, {compare = false, initial = 'first'} = {}) {
      test(name, async () => {
        await (ready ??= publish());
        let site = [initial, mode];
        const select = (variant, profile = mode) => { site = [variant, profile]; };
        const server = serve(() => site);
        let page, cold;
        try {
          page = await tab();
          if (compare) cold = await tab();
          await check({page, cold, select, origin: server.url.origin});
        } finally {
          try {
            await Promise.all([page?.close(), cold?.close()]);
          } finally { server.stop(true); }
        }
      }, 180_000);
    }

    publicationTest(`route publication keeps its router across a router rename/${mode}`, async ({page, origin, select}) => {
      await page.navigate(origin + home);
      const before = await at(page, home);
      await click(page, 'increment');
      assert.equal((await at(page, home)).value, 1);
      select('renamed');
      await page.reload();
      const after = await at(page, home);
      assert.deepEqual([after.scope, after.stack, after.value],
        [before.scope, before.stack, 0], 'renaming the router keeps the stack and initializes its root slot');
      assert.deepEqual(page.errors(), []);
    });
    for (const [label, oldScope] of [['without a scope', null], ['with a legacy scope', '01234567-89ab-4cde-8fab-0123456789af']]) {
      publicationTest(`route publication ignores route fields ${label}/${mode}`, async ({page, origin}) => {
        await page.navigate(origin + home);
        const before = await at(page, home);
        await click(page, 'next');
        await click(page, 'third');
        await at(page, end);
        await page.evaluate(`(() => {
          const {router} = navigation.currentEntry.getState();
          navigation.updateCurrentEntry({state:{...(${JSON.stringify(oldScope)} ? {scope:${JSON.stringify(oldScope)}} : {}),router,visitState:[42,"other draft"],focus:["other"],
            focusVisit:2,focusFrame:0,scroll:{visit:2,window:[0,0],nodes:[]},host:"retained"}});
        })()`);
        await page.reload();
        const after = await at(page, end);
        assert.notEqual(after.scope, before.scope);
        assert.deepEqual([after.stack, after.value, after.focus, after.scroll], [[home,end],0,false,false],
          'an unstamped entry supplies no route fields');
        assert.equal(await page.evaluate('navigation.currentEntry.getState().host'), 'retained');
        assert.deepEqual(page.errors(), []);
      });
    }
    for (const change of [...changes, ...rootChanges]) publicationTest(`route publication adopts by route schema after ${change}/${mode}`, async ({page, origin, select, cold}) => {
      await page.navigate(origin + home);
      await click(page, 'next');
      await at(page, middle);
      await click(page, 'third');
      const before = await at(page, end);
      await click(page, 'increment');
      assert.deepEqual([(await at(page,end)).value, before.stack], [1,[home,middle,end]]);
      select(change);
      await page.reload();
      const after = await at(page,end);
      await cold.navigate(origin + end);
      const direct = await at(cold,end);
      if (rootChanges.includes(change)) {
        assert.deepEqual([after.stack, after.value, after.scope], [before.stack,direct.value,before.scope],
          'a change to root slots keeps the router and initializes the root value');
      } else {
        assert.deepEqual([after.stack, after.value], [direct.stack,direct.value], 'a changed route table opens cold');
        assert.notEqual(after.scope,before.scope);
      }
      assert.deepEqual([...page.errors(), ...cold.errors()], []);
    }, {compare: true});
    publicationTest(`route publication restores the original scroller after insertion/${mode}`, async ({page, origin, select}) => {
      await page.navigate(origin + home);
      const before = await at(page, home);
      await page.evaluate(button('scroller') + '.scrollTop=120');
      await click(page, 'next');
      await at(page, middle);
      await page.evaluate('history.back()');
      assert.equal((await at(page,home)).position,120,'the departure records the original scroller');
      select('insertedScroller');
      await page.reload();
      const after = await at(page,home);
      assert.equal(after.scope,before.scope);
      const observed = [await page.evaluate(button('inserted-scroller') + '.scrollTop'),after.position];
      assert.deepEqual(page.errors(), []);
      if (JSON.stringify(observed) !== '[0,120]') assert.deepEqual(observed,[120,0],'the saved path resolves by position');
      assert.deepEqual(observed,[0,120],'an insertion preserves the original scroller position');
    });
    publicationTest(`route publication scope on reload and traversal/${mode}`, async ({page, origin, select, cold}) => {
      const mark = async () => {
        await click(page, 'increment');
        assert.equal(await page.evaluate(`${button('increment')}.focus();${button('scroller')}.scrollTop=120;${button('scroller')}.scrollTop`), 120, 'the declared scroller accepts a position');
      };
      await page.navigate(origin + home);
      const first = await at(page, home);
      await mark();
      await click(page, 'next');
      await at(page, middle);
      await mark();
      await click(page, 'third');
      await at(page, end);
      await mark();

      await click(page, 'next');
      await at(page, middle);
      await mark();
      await page.evaluate('history.back()');
      const captured = await at(page, end);
      assert.deepEqual([captured.focus, captured.scroll, captured.position], [true, true, 120], 'the browser traversal captures and restores the paths');

      select('rebuilt');
      await page.reload();
      const rebuilt = await at(page, end);
      assert.deepEqual([rebuilt.scope, rebuilt.stack, rebuilt.value, rebuilt.position, rebuilt.focus, rebuilt.scroll],
        [first.scope, [home, middle, end], 0, 120, true, true], 'an independently built publication adopts the router and positions');

      select('edited', mode === 'development' ? 'release' : 'development');
      await page.reload();
      const edited = await at(page, end);
      assert.deepEqual([edited.scope, edited.stack, edited.value, edited.position],
        [first.scope, [home, middle, end], 0, 120], 'the other profile with an edited button label adopts the router and positions');
      assert.equal(await page.evaluate(button('increment') + '.textContent'), '!state.scope.startsWith(scopeKey)');

      select('foreign');
      await page.reload();
      const fresh = await at(page, end);
      await cold.navigate(origin + end);
      const direct = await at(cold, end);
      assert.notEqual(fresh.scope, first.scope, 'a new routes table starts a new scope');
      assert.deepEqual([fresh.stack, fresh.view, fresh.value, fresh.position, fresh.active],
        [direct.stack, direct.view, direct.value, direct.position, direct.active], 'a foreign entry presents the cold open');
      assert.deepEqual([fresh.focus, fresh.scroll], [false, false], 'the first stamp drops old paths');

      await page.evaluate('history.forward()');
      const forward = await at(page, middle);
      assert.deepEqual([forward.scope, forward.stack, forward.value, forward.position, forward.active],
        [fresh.scope, [home, end, middle], 0, 0, null], 'toolbar Forward uses the foreign address');
      await page.evaluate('history.go(-2)');
      const back = await at(page, middle);
      assert.deepEqual([back.scope, back.stack, back.value, back.position, back.active],
        [fresh.scope, [home, end, middle], 0, 0, null], 'toolbar Back uses the foreign address');
      await page.evaluate('history.forward()');
      assert.deepEqual((await at(page, end)).stack, [home, end]);
      await click(page, 'root');
      assert.equal((await at(page, home)).index, fresh.index, 'app Back skips the foreign earlier root entry');
      assert.deepEqual([...page.errors(), ...cold.errors()], []);
    }, {compare: true});
    publicationTest(`route publication pop preserves the Forward draft after eviction/${mode}`, async ({page, origin}) => {
      await page.navigate(origin + home);
      await at(page,home);
      const documentStart = await page.evaluate('performance.timeOrigin');
      await click(page,'next');
      const original = await at(page,middle);
      await click(page,'third');
      await at(page,end);
      await click(page,'link-middle');
      const link = await at(page,middle);
      assert.deepEqual([link.index,link.id],[3,original.id],'both entries record the same visit');
      await page.navigate(origin + '/outside');
      await page.traverseDocument(-4);
      await at(page,home);
      assert.notEqual(await page.evaluate('performance.timeOrigin'),documentStart,'the root starts a new document');
      await page.evaluate('history.go(3)');
      const recreated = await at(page,middle);
      await page.evaluate('history.back()');
      await at(page,end);
      await click(page,'increment');
      assert.equal((await at(page,end)).value,1);
      await click(page,'to-b');
      const popped = await at(page,middle);
      await page.evaluate('history.forward()');
      await fixtureReady(page,'Forward moves to its entry',`navigation.currentEntry.index===${popped.index+1}`);
      await frames(page);
      const visible = await read(page);
      const paths = await page.evaluate("navigation.entries().slice(0,4).map(e=>new URL(e.url).pathname)");
      const actual = [recreated.id,popped.index,visible.path,visible.value,paths];
      const decided = [original.id,1,end,1,[home,middle,end,middle]];
      assert.deepEqual(page.errors(), []);
      assert.deepEqual(actual,decided,'a recreated visit preserves the Forward draft');
    }, {initial: 'pop'});
    for (const mixed of [false, true]) publicationTest(`route ids reserve later entries after eviction and reload/${mode}${mixed?'/mixed':''}`, async ({page, origin, select}) => {
      if (mode === 'development') await page.call('Page.addScriptToEvaluateOnNewDocument', {source:`(() => {
        const start = performance.now(), visits = [], entries = navigation.entries.bind(navigation);
        const read = NavigationHistoryEntry.prototype.getState;
        let scans = 0;
        navigation.entries = () => { scans++; return entries(); };
        NavigationHistoryEntry.prototype.getState = function() { visits.push(this.key); return read.call(this); };
        addEventListener('DOMContentLoaded', () => {
          window.startupHistory = [scans, visits.length, new Set(visits).size, performance.now() - start];
        }, {once:true});
      })()`});
      await page.navigate(origin + home);
      const first = await at(page, home);
      assert.equal(first.id, 0);
      if (mode === 'development') assert.deepEqual(await page.evaluate('startupHistory.slice(0,3)'), [0,1,1]);
      for (let i = 0; i < 6; i++) {
        await click(page, i%2 ? 'third' : 'next');
        assert.equal((await at(page, i%2 ? end : middle)).id, i+1);
      }
      await page.navigate(origin + '/outside');
      if (mixed) {
        select('foreign');
        await page.traverseDocument(-4);
        assert.notEqual((await at(page, middle)).scope, first.scope);
        for (let i = 0; i < 6; i++) await click(page, i%2 ? 'open-middle' : 'open-end');
        const foreign = await at(page, middle);
        assert.deepEqual([foreign.index, foreign.next], [3,8], 'a foreign counter is above the original counter');
        await page.traverseDocument(4);
        await fixtureReady(page, 'outside document settles before the next traversal',
          "location.pathname==='/outside'&&document.readyState==='complete'");
        select('first');
      }
      const [start, visit, push, destination] = mixed ? [end,2,'next',middle] : [middle,3,'third',end];
      await page.traverseDocument(mixed ? -5 : -4);
      const older = await at(page, start);
      assert.deepEqual([older.scope, older.id, older.next], [first.scope, visit, 7], 'an older entry reserves the later visits of its scope');
      if (mode === 'development') {
        const work = await page.evaluate('startupHistory');
        assert.deepEqual(work.slice(0,3), [1,8,8], 'native stamped startup reads each entry once');
        console.info('ROUTE_NATIVE_STARTUP_WORK', JSON.stringify(work));
      }

      const next = await page.evaluate(`(() => {
        const entry = navigation.currentEntry, state = entry.getState();
        state.router.next = ${visit + 1};
        navigation.updateCurrentEntry({state});
        const forward = navigation.entries().at(-2).getState().router.next;
        return [entry.getState().router.next, forward];
      })()`);
      assert.deepEqual(next,[visit+1,7],'reload starts below the surviving Forward counter');
      await page.reload();
      await click(page, push);
      const pushed = await at(page, destination);
      assert.equal(pushed.id, 7, 'the next push uses a fresh id after reload');
      await page.evaluate('history.back()');
      assert.equal((await at(page, start)).id, visit);
      await page.evaluate('history.forward()');
      const redone = await at(page, destination);
      assert.deepEqual([redone.id, redone.next], [pushed.id, pushed.next], 'Forward redoes the push below the reserved counter');
      assert.deepEqual(page.errors(), []);
    });
  }
}
