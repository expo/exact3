import assert from 'node:assert/strict';
import {copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {chromium, suiteBrowser} from '../../../tools/browser/launch.mjs';
import {documentFor} from '../routes-publication.mjs';
import {once} from '../support/differential.mjs';

function source(variant) {
  const control = variant.endsWith('-control');
  if (control) variant = variant.slice(0, -'-control'.length);
  const tab = variant === 'tabs' || variant.startsWith('pane-tabs');
  const render = variant === 'cold' ? 'request' : 'build';
  const panes = variant.startsWith('pane') ? (variant.endsWith('8') ? 8 : 1) : 0;
  const pane = control ? 'column height=160' : 'scroll height=160 overflow="auto"';
  const scrollers = Array.from({length:panes}, (_, i) => `      ${pane} testId="pane${i || ''}"
        text "Pane space" height=900 min-height=900
        text "${i ? 'Another target' : 'Pane target'}" id="pane-target${i || ''}"
        text "Pane tail" height=500 min-height=500
`).join('');
  if (variant.startsWith('pane-frame')) return `routes nav
  home "/" render=build
component FrameOnly
  state count = 0
  action increment
    count = count + 1
  view
    main
      text top(nav).name testId="screen"
      button press=increment
        text count.toString()
${scrollers}`;
  if (variant === 'pane-shared' || variant === 'pane-shared-tabs') {
    const sharedTabs = variant.endsWith('-tabs');
    return `routes nav
  tab home "/" render=build
    side "/side" render=build
  ${sharedTabs ? 'tab other "/other" render=build\n  ' : ''}notfound render=build
component SharedPane
  state count = 0
  action increment
    count = count + 1
  action goHome
    nav = go(nav, "/")
  action openHome
    nav = open(nav, "/")
  action replaceHome
    nav = replace(nav, "/")
  action popSide
    nav = back(nav)
  action pushBack
    nav = push(back(nav), "/side")
${sharedTabs ? `  action pick
    nav = select(nav, "other")
  action pickAndPush
    nav = push(select(nav, "other"), "/")
` : ''}  view
    main navigationKey="shared"
      text top(nav).name testId="screen"
      button press=increment testId="increment"
        text count.toString()
${['goHome','openHome','replaceHome','popSide','pushBack',...(sharedTabs ? ['pick','pickAndPush'] : [])].map(action =>
  `      button press=${action} testId="${action}"
        text "${action}"`).join('\n')}
      link href="/side" testId="side-link"
        text "Side"
${scrollers}      text "Space" height=1800
      text "Target" id="x"
      text "Tail" height=1200
`;
  }
  if (variant.startsWith('pane-retained') || variant.startsWith('pane-split')) {
    const split = variant.startsWith('pane-split') ? ' navigationSplit=280' : '';
    return `routes nav
  tab home "/" render=build
    detail "/detail" render=build
  tab other "/other" render=build
  notfound render=build
component PaneEntry
  action pick(tab: string)
    nav = select(nav, tab)
  view
    main navigationKey=\`\${top(nav).id}\`
      text top(nav).name testId="screen"
      row role="tablist"
        button role="tab" aria-controls="panel-home" press=pick("home")
          text "Home"
        button role="tab" aria-controls="panel-other" press=pick("other")
          text "Other"
      for tab in nav.tabs key=tab.name
        column role="tabpanel" id=\`panel-\${tab.name}\`
          for visit in tab.stack key=visit.id
            if visit.name == "home"
              column navigationKey=\`\${visit.id}\`${split}
${scrollers.replace(/^./gm, '          $&')}            else
              column navigationKey=\`\${visit.id}\`
                text visit.name
`;
  }
  return `routes nav
  ${tab ? 'tab ' : ''}home "/" render=build
    detail "/detail" render=${render}
      deep "/detail/deep" render=${render}
    side "/side" render=build
  ${tab ? 'tab other "/other" render=build\n  ' : ''}notfound render=build
component FragmentEntry
  state count = 0
  action increment
    count = count + 1
  action follow(url: string)
    nav = go(nav, url)
  action previous
    nav = back(nav)
  view
    main navigationKey=\`\${top(nav).id}\` navigate=follow
      text top(nav).name testId="screen"
      button press=increment testId="increment"
        text count.toString()
      if top(nav).name == "home"
        link href="/detail" testId="first"
          text "Detail"
      if top(nav).name == "detail"
        link href="/side#x" testId="second"
          text "Side"
        button press=previous testId="back"
          text "Back"
${scrollers}      text "Space" height=1800
      text "Target" id="x"
      text "Tail" height=1200
      text "/*continuation{*/" testId="authored-marker"
`;
}

function publish(root, variant, profile) {
  const app = join(root, variant), dir = join(root, variant + '-' + profile);
  mkdirSync(app, {recursive:true});
  copyFileSync(new URL('history-app.json', import.meta.url), join(app, 'app.json'));
  writeFileSync(join(app, 'app.contract'), source(variant));
  const result = Bun.spawnSync(['cargo', 'test', '-q', '-p', 'exact-static-web', '--test',
    'cold-entries', 'route_loading_publication', '--', '--ignored', '--exact'], {
    env:{...Bun.env, CARGO_INCREMENTAL:'0',
      EXACT_ROUTE_LOADING_BUILD:JSON.stringify([app, dir, profile === 'development', false])},
  });
  assert.equal(result.exitCode, 0, result.stdout.toString() + result.stderr.toString());
  if (/^pane-(retained|split)/.test(variant) && !variant.endsWith('-control')) {
    const html = readFileSync(join(dir, 'index.html'), 'utf8');
    assert.match(html, /function routeScrollConfirm\(/, 'the fixture selects retained-scroll');
    assert.equal(html.includes('function routeScrollFinishList('), variant.startsWith('pane-split'),
      'only the declared split selects split-top');
  }
  return dir;
}

function documentHost(dir, seed, cache) {
  const rows = JSON.parse(readFileSync(join(dir, 'routes.json'), 'utf8'));
  const home = readFileSync(join(dir, 'index.html'), 'utf8');
  const side = seed?.side && seed.side(readFileSync(join(dir, documentFor(rows, '/side').document), 'utf8'));
  const missing = seed?.missing && seed.missing(readFileSync(join(dir, documentFor(rows, '/missing').document), 'utf8'));
  const patchedHome = seed?.home && seed.home(home);
  const seeded = typeof seed === 'function' && seed(home);
  let blocked = false;
  const server = Bun.serve({hostname:'127.0.0.1', port:0, fetch(request) {
    const url = new URL(request.url);
    const headers = {'content-type':'text/html', 'cache-control':cache ? 'max-age=60' : 'no-store'};
    if (blocked) headers['content-security-policy'] = "script-src 'none'";
    if (url.pathname === '/outside') return new Response('<p>Outside</p>', {headers});
    const row = documentFor(rows, url.pathname + url.search);
    if (row.redirect) return Response.redirect(new URL(row.redirect, url), row.status);
    const html = row.document === 'index.html' ? seeded || patchedHome || home : side && url.pathname === '/side'
      ? side : missing && url.pathname === '/missing' ? missing : readFileSync(join(dir, row.document), 'utf8');
    return new Response(html, {headers, status:row.status ?? 200});
  }});
  return {server, block: value => { blocked = value; }};
}

async function snapshot(page) {
  return page.evaluate(async () => {
    const frame = window.scrollOpenFrame || requestAnimationFrame;
    await new Promise(resolve => frame(() => frame(resolve)));
    const entry = navigation.currentEntry, target = document.getElementById('x');
    const pane = document.querySelector('[data-testid=pane]'), paneTarget = document.getElementById('pane-target');
    const clip = pane?.getBoundingClientRect(), bounds = paneTarget?.getBoundingClientRect();
    if (window.scrollOpenWork) window.scrollOpenWork.end ??= performance.now();
    const state = entry.getState();
    return {
      persisted:window.fragmentPersisted, stack:state?.router?.stack.map(visit => visit.slice(0,3)), savedOffset:state?.scroll?.window?.[1],
      savedPanes:state?.scroll?.nodes.map(row => row[2]),
      pane:pane?.scrollTop, paneVisible:clip && bounds && bounds.top >= Math.max(0,clip.top) &&
        bounds.bottom <= Math.min(innerHeight,clip.bottom),
      screen:document.querySelector('[data-testid=screen]:not([inert] *)')?.textContent ?? document.body.innerText.trim(),
      address:location.pathname+location.search+location.hash,
      key:entry.key, startKey:window.startKey, status:document.body.routeCheck?.entry?.status,
      visit:state?.router?.stack.at(-1),
      tab:state?.router?.tab,
      offset:scrollY, target:target?.getBoundingClientRect().top,
      rewrites:window.addressRewrites,
    };
  });
}

function at(step, screen, address, key = step.startKey) {
  assert.equal(step.screen, screen, 'fragment open screen');
  assert.equal(step.address, address, 'fragment open address');
  assert.ok(key, 'the browser supplies an entry key');
  assert.equal(step.key, key, 'fragment open entry key');
}

async function blockScripts(page, origin, path) {
  await page.route(origin+path.split('#',1)[0], async route => {
    const response = await route.fetch();
    await route.fulfill({response, headers:{...response.headers(), 'content-security-policy':"script-src 'none'"}});
  });
}

async function noScripts(context, origin, path) {
  const page = await context.newPage();
  try {
    await blockScripts(page, origin, path);
    assert.equal((await page.goto(origin+path)).status(), 200);
    return await snapshot(page);
  } finally { await page.close(); }
}

const journeys = {
  async authoredBack({page, open}) {
    for (const address of ['/', '/#x']) {
      const home = await open(address);
      at(home, 'home', address);
      await page.getByTestId('first').click();
      const detail = await snapshot(page);
      at(detail, 'detail', '/detail', detail.key);
      assert.notEqual(detail.key, home.key);
      await page.getByTestId('back').click();
      at(await snapshot(page), 'home', address, home.key);
      await page.goForward();
      at(await snapshot(page), 'detail', '/detail', detail.key);
    }
  },
  async link({page, open, profile}, fragment = '') {
    const home = await open('/#x');
    at(home, 'home', '/#x');
    assert.equal(home.visit?.[5], fragment, 'the visit keeps the fragment supplied to the route codec');
    assert.equal(home.rewrites, 0, 'an already canonical open makes no rewrite');
    assert.equal(await page.getByTestId('authored-marker').textContent(), '/*continuation{*/');
    if (profile === 'development') assert.equal(home.status, 200);
    await page.getByTestId('first').click();
    const detail = await snapshot(page);
    at(detail, 'detail', '/detail', detail.key);
    assert.notEqual(detail.key, home.key);
    await page.goBack();
    at(await snapshot(page), 'home', '/#x', home.key);
    await page.goForward();
    at(await snapshot(page), 'detail', '/detail', detail.key);
  },
  async canonical({open, profile}) {
    for (const fragment of ['x', 'abcdefghijklmnop']) {
      const home = await open('/?campaign=mail#'+fragment);
      at(home, 'home', '/#'+fragment);
      assert.equal(home.visit?.[2], '/');
      assert.equal(home.rewrites, 1, 'a canonicalizing open rewrites once');
      if (profile === 'development') assert.equal(home.status, 200);
    }
  },
  async deep({page, open, profile}) {
    const outside = await open('/outside');
    at(outside, 'Outside', '/outside');
    const deep = await open('/detail/deep#x');
    at(deep, 'deep', '/detail/deep#x');
    assert.notEqual(deep.key, outside.key);
    if (profile === 'development') assert.equal(deep.status, 200);
    await page.goBack();
    at(await snapshot(page), 'Outside', '/outside', outside.key);
  },
  async unknown({open, profile}) {
    const plain = await open('/missing', 404);
    at(plain, 'notfound', '/missing');
    const outside = await open('/outside');
    at(outside, 'Outside', '/outside');
    const fragment = await open('/missing#x', 404);
    at(fragment, plain.screen, '/missing#x');
    assert.notEqual(fragment.key, plain.key);
    if (profile === 'development') assert.deepEqual([plain.status, fragment.status], [404, 404]);
  },
  async reload({page, open}) {
    const initial = await open('/#x');
    at(initial, 'home', '/#x');
    assert.equal((await page.reload()).status(), 200);
    at(await snapshot(page), 'home', '/#x', initial.key);
  },
  async departure({page, open}) {
    const initial = await open('/#x');
    at(initial, 'home', '/#x');
    const outside = await open('/outside');
    at(outside, 'Outside', '/outside');
    assert.notEqual(outside.key, initial.key);
    await page.goBack();
    at(await snapshot(page), 'home', '/#x', initial.key);
  },
  async scroll({context, origin, open}) {
    const before = await noScripts(context, origin, '/#x'), after = await open('/#x');
    at(before, 'home', '/#x');
    at(after, before.screen, before.address);
    assert.equal(before.visit, undefined);
    assert.ok(after.visit, 'the live session stamps the entry');
    assert.ok(before.offset > 1500, 'the browser reaches the far target before activation');
    assert.deepEqual([after.offset, after.target], [before.offset, before.target], 'the session preserves the browser fragment placement');
  },
};

async function reloadStack({page, context, origin, open}) {
  const home = await open('/#x');
  at(home, 'home', '/#x');
  await page.getByTestId('first').click();
  const detail = await snapshot(page);
  at(detail, 'detail', '/detail', detail.key);
  assert.notEqual(detail.key, home.key);
  await page.getByTestId('second').click();
  const side = await snapshot(page);
  at(side, 'side', '/side#x', side.key);
  assert.notEqual(side.key, detail.key);
  assert.deepEqual(side.stack.map(visit => visit[1]), ['home','detail','side']);
  const offset = 412;
  await page.evaluate(y => scrollTo(0,y), offset);
  assert.equal((await snapshot(page)).offset, offset);
  const loaded = page.waitForEvent('load');
  await page.evaluate(() => setTimeout(() => navigation.reload(),0));
  await loaded;
  const reloaded = await snapshot(page);
  at(reloaded, 'side', '/side#x', side.key);
  assert.deepEqual(reloaded.stack, side.stack, 'reload adopts the visits of the non-declared stack');
  assert.equal(reloaded.savedOffset, offset, 'reload reads the captured window offset');
  assert.equal(reloaded.offset, offset, 'reloaded window returns to the saved offset');
  const cold = await noScripts(context, origin, '/side#x');
  assert.equal(cold.screen, 'side');
  assert.equal(cold.stack, undefined);
  assert.ok(cold.offset > 1500 && cold.target >= 0 && cold.target < 850,
    'the browser uses the fragment target when scripts are blocked on a fresh document');
  await blockScripts(page, origin, '/side#x');
  assert.equal((await page.reload()).status(), 200);
  const blocked = await snapshot(page);
  at(blocked, 'side', '/side#x', side.key);
  assert.equal(blocked.offset, offset, 'native reload retains its previous window offset with scripts blocked');
  console.info('FRAGMENT_RELOAD', JSON.stringify({saved:reloaded.savedOffset, active:reloaded.offset,
    blockedReload:blocked.offset, blockedCold:cold.offset, blockedColdTarget:cold.target}));
}

function refuseOpening(html, point) {
  const turn = 'function turn(body){';
  let refusal = "body=()=>{patch(r,view());window.fragmentRefused='body';throw Error('opening body refused');};";
  if (point !== 'body') {
    const write = point === 'stamp' ? 'navigation.updateCurrentEntry' : 'history.replaceState';
    refusal = `const write=${write};${write}=function(){${write}=write;window.fragmentRefused='${point}';throw Error('opening history write refused');};`;
  }
  return once(html, turn,
    // The route inputs run on the refused entry, before any native link creates another entry.
    "window.fragmentOpen=raw=>turn(()=>{nav=routeMove('open',nav,raw);});window.fragmentLink=raw=>routeInput(raw,null);"+turn+
    "if(!window.fragmentStarted){window.fragmentStarted=true;"+refusal+"}");
}

async function refusedEntry({page, open}, point, path, screen, hash) {
  const address = path + (point === 'rewrite' ? '?campaign=mail' : '') + hash;
  const refused = await open(address, path === '/missing' ? 404 : 200);
  at(refused, screen, path === '/missing' && point === 'stamp' ? '/'+hash : address);
  assert.equal(await page.evaluate(() => window.fragmentRefused), point);
  assert.equal(await page.evaluate(() => navigation.currentEntry.getState()), undefined,
    'the refused opening turn leaves the entry without state');
  return refused;
}

const refusedMoves = {
  link: ['/', 'home', 'side-link', '/side', 'side'],
  go: ['/', 'home', 'goHome', '/', 'home'],
  replace: ['/', 'home', 'replaceHome', '/', 'home'],
  back: ['/side', 'side', 'popSide', '/', 'home'],
  select: ['/', 'home', 'pick', '/other', 'other', 'other'],
  'select and push to the opening URL': ['/', 'home', 'pickAndPush', '/', 'home', 'other'],
  'notfound and open home at the opening URL': ['/missing', 'notfound', 'openHome', '/', 'home'],
  'back and push to the opening URL': ['/side', 'side', 'pushBack', '/side', 'side'],
  'host open at the opening URL': ['/', 'home', null, '/', 'home'],
};

function refusedPublication(point, path, spend = true) {
  const patch = html => {
    if (!spend) html = once(html, 'd||(fresh=0);', '');
    if (path === '/missing') {
      // Keep the published notfound row while making its canonical address collide with home.
      html = once(html, 'router=start.router;', "router=start.router;d.url='/';");
    }
    return refuseOpening(html, point);
  };
  return {[path === '/side' ? 'side' : path === '/missing' ? 'missing' : 'home']:patch};
}

async function refusedOpen(env, point, [path, screen, action, destination, next, tab]) {
  const {page} = env;
  const refused = await refusedEntry(env, point, path, screen, '#pane-target');
  assert.ok(refused.pane > 0 && refused.paneVisible, 'the browser places the fragment before the route verb');
  const pane = page.getByTestId('pane');
  await pane.evaluate(node => { window.refusedPane = node; node.scrollTop = 320; });
  assert.deepEqual(await pane.evaluate(node => [node.scrollTop, navigation.currentEntry.getState()]), [320,undefined]);
  if (action === 'side-link') await page.getByTestId(action).evaluate(node => window.fragmentLink(node.pathname));
  else if (action) await page.getByTestId(action).evaluate(node => node.click());
  else assert.equal(await page.evaluate(raw => window.fragmentOpen(raw), destination), 'Accepted');
  const accepted = await snapshot(page);
  at(accepted, next, destination + '#pane-target', refused.key);
  assert.equal(accepted.visit?.[2], destination, 'the follow-up stamps the route on the refused entry');
  if (tab) assert.equal(accepted.tab, tab, 'the first route turn selects the other tab');
  assert.equal(await pane.evaluate(node => node === window.refusedPane), true, 'the pane stays mounted');
  assert.equal(accepted.pane, 0, 'the first accepted route resets the shared pane');
}

async function openingAction(env, point) {
  const {page} = env;
  const refused = await refusedEntry(env, point, '/', 'home', '#pane-target');
  assert.ok(refused.pane > 0 && refused.paneVisible, 'the browser places the target before the action');
  await page.getByTestId('increment').evaluate(node => node.click());
  const accepted = await snapshot(page);
  at(accepted, 'home', '/#pane-target', refused.key);
  assert.ok(accepted.visit, 'the action stamps the entry');
  assert.equal(await page.getByTestId('increment').textContent(), '1');
  assert.deepEqual([accepted.pane,accepted.paneVisible], [refused.pane,true],
    'the action keeps the browser target in view');
}

async function lateFragment(env) {
  const {page} = env, refused = await refusedEntry(env, 'body', '/', 'home', '#x');
  await page.evaluate(() => location.hash = 'late');
  await page.waitForURL(url => url.hash === '#late');
  const native = await snapshot(page);
  at(native, 'home', '/#late', native.key);
  assert.notEqual(native.key, refused.key);
  assert.equal(native.visit, undefined, 'the native fragment move writes no router');
  assert.equal(await page.evaluate(() => window.fragmentOpen('/side')), 'Accepted');
  const accepted = await snapshot(page);
  at(accepted, 'side', '/side', native.key);
}

async function paneFragment({context, origin, open, engine, profile}, address = '/#pane-target') {
  const cold = await noScripts(context, origin, address);
  assert.ok(cold.pane > 0 && cold.paneVisible, 'cold HTML scrolls the pane to its target');
  const active = await open(address);
  at(active, 'home', cold.address);
  assert.equal(cold.visit, undefined);
  assert.ok(active.visit, 'the session stamps the entry');
  console.info('PANE_OPEN_TARGET', JSON.stringify({engine,profile,address,cold:cold.pane,live:active.pane}));
  assert.deepEqual([active.pane,active.paneVisible], [cold.pane,cold.paneVisible],
    'the opening turn preserves the pane target and offset');
}

async function paneReload({page, open}) {
  const address = '/#pane-target', initial = await open(address);
  await page.getByTestId('pane').evaluate(pane => { pane.scrollTop = 320; });
  assert.equal((await snapshot(page)).pane, 320);
  const loaded = page.waitForEvent('load');
  await page.evaluate(() => setTimeout(() => navigation.reload(),0));
  await loaded;
  const reloaded = await snapshot(page);
  at(reloaded, 'home', address, initial.key);
  assert.deepEqual(reloaded.savedPanes, [320], 'reload has a compatible captured record');
  assert.deepEqual([reloaded.pane,reloaded.paneVisible], [320,false], 'the record places the pane on reload');
}

async function paneEntryCases({page, context, origin, open, profile, engine, block}) {
  const pane = page => page.getByTestId('pane');
  const move = page => pane(page).evaluate(node => {
    node.scrollTop = 320;
    scrollTo(0, 30);
  });
  await open('/');
  await move(page);
  const loaded = page.waitForEvent('load');
  await page.evaluate(() => setTimeout(() => navigation.reload(),0));
  await loaded;
  const saved = await page.evaluate(() => navigation.currentEntry.getState());
  assert.deepEqual(saved.scroll.window, [0,30]);
  assert.deepEqual(saved.scroll.nodes.map(row => row[2]), [320]);
  const {scroll, ...stamped} = saved;
  const foreign = {...saved, scope:'foreign'};
  const cases = [
    ['no state', '', undefined],
    ['compatible', '', saved],
    ['stamped without scroll', '', stamped],
    ['foreign', '', foreign],
    ['foreign fragment', '#pane-target', foreign],
    ['embedder', '#pane-target', {}],
  ];
  for (const back of [false,true]) for (const [kind, hash, state] of cases) {
    const results = [];
    for (const blocked of [true,false]) {
      const target = await context.newPage();
      try {
        // Firefox can cache a no-store page. An unload listener forces a document return.
        if (engine === 'firefox') await target.addInitScript(() => addEventListener('unload', () => {}));
        block(true);
        await target.goto(origin+'/'+hash);
        await move(target);
        assert.equal(await pane(target).evaluate(node => node.scrollTop), 320);
        if (state !== undefined) await target.evaluate(value => navigation.updateCurrentEntry({state:value}), state);
        assert.deepEqual(await target.evaluate(() => navigation.currentEntry.getState()), state);
        if (back) await target.goto(origin+'/outside');
        block(blocked);
        if (back) await target.goBack({waitUntil:'load'});
        else await target.reload();
        const restored = await snapshot(target);
        if (back) assert.equal(restored.persisted, false, 'Back loads a document outside the back-forward cache');
        if (blocked) assert.deepEqual(restored.visit, state?.router?.stack.at(-1), 'blocked scripts leave the entry intact');
        else assert.ok(restored.visit, 'the session stamps the entry');
        results.push([restored.pane,restored.offset]);
      } finally { await target.close(); }
    }
    const [cold, live] = results;
    const opening = back ? 'Back' : 'reload';
    console.info('PANE_OPEN_ENTRY', JSON.stringify({engine,profile,opening,kind,cold,live}));
    if (kind === 'no state') {
      assert.ok(cold[0] === 0 || cold[0] === 320, 'the browser resets the pane or restores its saved offset');
      assert.deepEqual(live, cold, 'an entry with no state keeps the browser positions');
    } else {
      const expected = kind === 'compatible' ? [320,30] : [0, kind === 'foreign' ? 0 : cold[1]];
      assert.deepEqual(live, expected, `${kind} on ${opening} uses the ordinary restore`);
    }
  }
}

function observeScrollOpen() {
  const work = window.scrollOpenWork = {writes:0, methods:0, frames:0, reads:0, start:performance.now()};
  const getState = NavigationHistoryEntry.prototype.getState;
  NavigationHistoryEntry.prototype.getState = function () {
    if (work.end === undefined) work.reads++;
    return getState.call(this);
  };
  for (const key of ['scrollLeft','scrollTop']) {
    const descriptor = Object.getOwnPropertyDescriptor(Element.prototype, key);
    Object.defineProperty(Element.prototype, key, {...descriptor, set(value) {
      if (work.end === undefined && this.dataset?.testid?.startsWith('pane')) work.writes++;
      descriptor.set.call(this,value);
    }});
  }
  for (const key of ['scrollTo','scroll','scrollBy','scrollIntoView']) {
    const scroll = Element.prototype[key];
    Element.prototype[key] = function (...args) {
      if (work.end === undefined) work.methods++;
      return scroll.apply(this, args);
    };
  }
  const frame = window.scrollOpenFrame = requestAnimationFrame.bind(window);
  window.requestAnimationFrame = callback => {
    if (work.end === undefined) work.frames++;
    return frame(callback);
  };
}

async function paneOpenWork({context, page, open}, panes) {
  await context.addInitScript(observeScrollOpen);
  const active = await open('/');
  at(active, 'home', '/');
  assert.ok(active.visit, 'the session stamps the unrecorded entry');
  assert.equal(await page.locator('[data-testid^=pane]').count(), panes);
  return page.evaluate(() => {
    const {writes,methods,frames,reads,start,end} = window.scrollOpenWork;
    return {writes,methods,frames,reads,ms:end-start};
  });
}

const resetUnrecordedPane = html => once(html, '&&place)routeScrollRestore(!published&&!foreign)',
  ')routeScrollRestore(!published&&!foreign)');

async function cacheReturn({page, open}) {
  const initial = await open('/#x');
  at(initial, 'home', '/#x');
  await page.getByTestId('increment').click();
  await open('/outside');
  await page.goBack({waitUntil:'commit'});
  const returned = await snapshot(page);
  at(returned, 'home', '/#x', initial.key);
  assert.equal(returned.persisted, true, 'pageshow reports a back-forward cache return');
  assert.equal(await page.getByTestId('increment').textContent(), '1');
}


export function fragmentOpenTests({test, afterAll}) {
  let root, cacheBrowser;
  const sites = new Map(), browsers = new Map();
  afterAll(async () => {
    try { for (const browser of browsers.values()) await (await browser).close(); await cacheBrowser?.close(); }
    finally { if (root) rmSync(root, {recursive:true, force:true}); }
  });

  async function run(variant, profile, journey, seed, cache = false, engine = 'chromium') {
    root ??= mkdtempSync(join(tmpdir(), 'exact-fragment-open-'));
    const name = variant+'/'+profile;
    if (!sites.has(name)) sites.set(name, publish(root, variant, profile));
    const {server, block} = documentHost(sites.get(name), seed, cache);
    try {
      if (!cache && !browsers.has(engine)) browsers.set(engine, suiteBrowser(engine));
      const launcher = cache
        ? cacheBrowser ??= await suiteBrowser('chromium', {needs:['bfcache'], ignoreDefaultArgs:['--disable-back-forward-cache']})
        : await browsers.get(engine);
      const context = await launcher.newContext({viewport:{width:1100, height:850}});
      try {
        await context.addInitScript(() => {
          addEventListener('pageshow', event => window.fragmentPersisted = event.persisted);
          window.startKey = navigation.currentEntry?.key;
          window.addressRewrites = 0;
          const replace = history.replaceState.bind(history);
          history.replaceState = (...args) => {
            window.addressRewrites++;
            return replace(...args);
          };
        });
        const page = await context.newPage(), errors = [], origin = server.url.origin;
        page.on('pageerror', error => errors.push(error.message));
        const open = async (path, status = 200) => {
          assert.equal((await page.goto(origin+path)).status(), status, 'document status for '+path);
          return snapshot(page);
        };
        await journey({page, context, origin, open, profile, engine, block});
        assert.deepEqual(errors, [], 'no page exceptions');
      } finally { await context.close(); }
    } finally { server.stop(true); }
  }

  for (const variant of ['whole', 'tabs', 'cold'])
    for (const profile of ['release', 'development'])
      for (const [name, journey] of Object.entries(journeys))
        test(`fragment open ${variant}/${profile} ${name}`, () => run(variant, profile, journey), 60000);

  let cache = false;
  try { cache = !!chromium({needs:['bfcache']}); }
  catch (error) { console.info('FRAGMENT_CACHE_UNAVAILABLE', error.message); }
  for (const profile of ['release', 'development']) {
    if (cache) test(`fragment open returns from the cache/${profile}`, () => run('whole', profile, cacheReturn, undefined, true), 60000);
    test(`fragment open reload adopts stack and scroll/${profile}`, () => run('pane', profile, reloadStack), 60000);
    for (const point of ['body', 'stamp', 'rewrite']) {
      for (const [name, move] of Object.entries(refusedMoves)) {
        const fixture = move[5] ? 'pane-shared-tabs' : 'pane-shared';
        const runMove = spend => run(fixture, profile, env => refusedOpen(env, point, move),
          refusedPublication(point, move[0], spend));
        test(`fragment open places after ${point} refusal via ${name}/${profile}`,
          () => runMove(true), 60000);
        test(`fragment open refuses unspent scope after ${point} refusal via ${name}/${profile}`,
          () => assert.rejects(() => runMove(false), error => error.code === 'ERR_ASSERTION' &&
            error.message.startsWith('the first accepted route resets the shared pane') &&
            error.actual === 320 && error.expected === 0), 60000);
      }
      test(`fragment open action keeps the fragment after ${point} refusal/${profile}`,
        () => run('pane-shared', profile, env => openingAction(env, point), refusedPublication(point, '/')), 60000);
    }
    test(`fragment open refuses losing the mark without a route verb/${profile}`, async () => {
      const seed = html => refuseOpening(once(html, 'state===void 0&&fresh||{}', '{}'), 'stamp');
      await assert.rejects(() => run('pane-shared', profile, env => openingAction(env, 'stamp'), seed),
        error => error.code === 'ERR_ASSERTION' && error.message.startsWith('the action keeps the browser target in view') &&
          error.actual[0] === 0 && error.actual[1] === false && error.expected[1] === true);
    }, 60000);
    test(`fragment open awaited refused opening turn releases the fragment/${profile}`, async () => {
      await assert.rejects(() => run('pane-shared', profile, lateFragment, html => refuseOpening(html, 'body')),
        error => error.code === 'ERR_ASSERTION' && error.message.startsWith('fragment open address') &&
          error.actual === '/side#late' && error.expected === '/side');
    }, 60000);
    for (const engine of ['chromium','firefox',...(process.platform === 'darwin' ? ['webkit'] : [])]) {
      test(`fragment open pane target placement/${engine}/${profile}`,
        () => run('pane', profile, paneFragment, undefined, false, engine), 60000);
      test(`fragment open pane text directive/${engine}/${profile}`,
        () => run('pane', profile, env => paneFragment(env, '/#:~:text=Pane%20target'), undefined, false, engine), 60000);
      test(`fragment open pane reload/${engine}/${profile}`,
        () => run('pane', profile, paneReload, undefined, false, engine), 60000);
      test(`fragment open entry matrix/${engine}/${profile}`,
        () => run('pane', profile, paneEntryCases, undefined, false, engine), 60000);
    }
    test(`fragment open rejects resetting an unrecorded pane/${profile}`, async () => {
      await assert.rejects(() => run('pane', profile, paneFragment, resetUnrecordedPane),
        error => error.code === 'ERR_ASSERTION' &&
          error.message.startsWith('the opening turn preserves the pane target and offset') &&
          error.actual[0] === 0 && error.actual[1] === false && error.expected[1] === true);
    }, 60000);
    test(`fragment open rejects comparing the full entry address/${profile}`, async () => {
      const seed = html => once(html, "e.url?.split('#',1)[0]===url", 'e.url===url');
      await assert.rejects(() => run('whole', profile, journeys.authoredBack, seed),
        error => error.code === 'ERR_ASSERTION' && error.message.startsWith('fragment open address') &&
          error.actual === '/' && error.expected === '/#x');
    }, 60000);
    test(`fragment open rejects losing the saved stack/${profile}`, async () => {
      const seed = {side:html => once(html, 'router=start.router;', 'router=null;')};
      await assert.rejects(() => run('pane', profile, reloadStack, seed),
        error => error.code === 'ERR_ASSERTION' && error.message.startsWith('reload adopts the visits of the non-declared stack') &&
          error.actual.map(visit => visit[1]).join() === 'home,side');
    }, 60000);
    test(`fragment open parses hash via compiled route codec/${profile}`, async () => {
      const open = 'const d=routeURL(routeAddress()';
      const seed = html => once(html, open+',true),router=start.router;', open+'+location.hash,true),router=start.router;');
      await run('whole', profile, context => journeys.link(context, 'x'), seed);
    }, 60000);

    test(`fragment open rejects dropping the hash during the first stamp/${profile}`, async () => {
      const stamp = "](null,'',published?url:url+location.hash);record=null;";
      const seed = html => once(html, stamp, "](null,'',url);record=null;");
      await assert.rejects(() => run('whole', profile, journeys.canonical, seed),
        error => error.code === 'ERR_ASSERTION' && error.message.startsWith('fragment open address') &&
          error.expected === '/#x' && error.actual === '/');
    }, 60000);
  }
  for (const variant of ['pane','pane-frame','pane-tabs','pane-retained','pane-split']) for (const panes of [1,8]) {
    test(`fragment open unrecorded work/${variant}/${panes}`, async () => {
      const fixture = panes === 1 ? variant : variant + panes;
      let control;
      await run(fixture+'-control', 'development', async env => { control = await paneOpenWork(env, panes); });
      assert.deepEqual([control.writes,control.methods], [0,0], 'the control has no element scroll work');
      assert.equal(control.reads, 1, 'the control reads the opening entry once');
      const journey = async env => {
        const work = await paneOpenWork(env, panes);
        console.info('PANE_OPEN_WORK', JSON.stringify({fixture,panes,control,...work}));
        assert.equal(work.reads, 1, 'activation reads the opening entry once');
        assert.deepEqual([work.writes,work.methods,work.frames-control.frames], [0,0,0],
          'an unrecorded open queues no scroll placement');
      };
      await run(fixture, 'development', journey);
      await assert.rejects(() => run(fixture, 'development', journey, resetUnrecordedPane),
        error => error.code === 'ERR_ASSERTION' &&
          error.message.startsWith('an unrecorded open queues no scroll placement') &&
          error.actual[0] === 2 * panes && error.actual[1] === 0 && error.actual[2] === 1);
      if (variant === 'pane') {
        const seed = html => once(html, 'const state=historyEntry().getState();',
          'historyEntry().getState();const state=historyEntry().getState();');
        await assert.rejects(() => run(fixture, 'development', journey, seed),
          error => error.code === 'ERR_ASSERTION' && error.message.startsWith('activation reads the opening entry once') &&
            error.actual === 2 && error.expected === 1);
      }
    }, 60000);
  }
}
