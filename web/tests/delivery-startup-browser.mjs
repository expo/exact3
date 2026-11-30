import {afterAll, beforeAll, describe, expect, test} from 'bun:test';
import {mkdtempSync, readFileSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {cdpBrowser, suiteBrowser} from '../../tools/browser/launch.mjs';
import {fixtureReady, stableScroll} from './support/browser.mjs';
import {withoutStartupRefusal} from './support/reply-script.mjs';
import {firstCaptureTests} from './delivery-first-capture.mjs';
import './delivery-cold-scroll-browser.test.mjs';

const modes = ['release', 'development'];
const read = id => `document.querySelector('[data-testid="${id}"]:not([inert] *)')`;
function once(text, anchor, replacement) {
  expect(text.split(anchor).length - 1, anchor).toBe(1);
  return text.replace(anchor, () => replacement);
}
function observe({hold, preAdopt, dropTap, throwPath, journal, historyGap, fakeClock, dropKeys, countScroll, countHold}) {
  const stats = self.startup = {order: [], boundaries: [], requests: [], replies: [], aborts: [], clicks: [], errors: [],
    decodes:0, tasks:0, scheduled:0, identity:crypto.randomUUID(), shown:[]};
  addEventListener('pageshow', event => stats.shown.push(event.persisted));
  addEventListener('pagehide', event => stats.exited = event.persisted);
  const find = id => document.querySelector(`[data-testid="${id}"]`);
  if (countScroll) {
    stats.offsets = 0;
    for (const property of ['scrollLeft', 'scrollTop']) {
      const descriptor = Object.getOwnPropertyDescriptor(Element.prototype, property);
      Object.defineProperty(Element.prototype, property, {...descriptor, get() {
        if (this.dataset?.testid?.startsWith('count-scroll-')) stats.offsets++;
        return descriptor.get.call(this);
      }});
    }
  }
  const nativeTimer = setTimeout.bind(self);
  if (fakeClock) {
    Object.assign(stats, {clockNow:100, wakes:new Set(), peakWakes:0});
    self.exactClock = {
      now: () => stats.clockNow,
      clear: wake => stats.wakes.delete(wake),
      set(run, delay) {
        const wake = {run, delay};
        stats.wakes.add(wake);
        stats.peakWakes = Math.max(stats.peakWakes, stats.wakes.size);
        return wake;
      },
    };
  }
  if (dropKeys) addEventListener('keydown', event => {
    if (event.key === 'ArrowRight') event.stopImmediatePropagation();
  }, true);
  self.beforeActivation = () => {
    const saved = sessionStorage.getItem('startup-record');
    if (saved) navigation.updateCurrentEntry({state:JSON.parse(saved)});
    if (historyGap) {
      history.replaceState(null, '', '/other');
      history.pushState(null, '', '/');
    }
    if (journal) {
      const stringify = JSON.stringify;
      JSON.stringify = (value, ...args) => {
        if (value?.url === 'https://delivery.example/inventory' && stats.inside === undefined) {
          const mark = find('mark');
          if (mark?.onclick) {
            stats.inside = null;
            mark.dispatchEvent(new MouseEvent('click', {bubbles:true}));
            stats.inside = find('marked').textContent;
          } else if (!stats.journalQueued) {
            stats.journalQueued = true;
            queueMicrotask(() => mark.click());
          }
        }
        return stringify(value, ...args);
      };
    }
    stats.cold = [find('marked')?.textContent, !!find('mark')?.onclick, !!find('row-0')];
    stats.coldPending = find('load-state')?.textContent;
    stats.activationState = [document.visibilityState, document.prerendering];
    stats.activationAt = performance.now();
    nativeTimer(() => stats.order.push(['between', !!find('mark')?.onclick]), 0);
    if (countHold) {
      const work = stats.holdWork = {timers:0, cleared:0, added:0, removed:0};
      const clear = self.clearTimeout;
      self.clearTimeout = id => {
        if (id !== undefined && id === work.timer) {
          work.cleared++;
          work.elapsed = performance.now() - work.started;
        }
        clear(id);
      };
      const add = self.addEventListener;
      self.addEventListener = function (type, listener, options) {
        if (listener.name === 'open' && (type === 'pointerdown' || type === 'keydown')) {
          work.added++;
          options.signal.addEventListener('abort', () => work.removed++, {once:true});
        }
        return add.call(this, type, listener, options);
      };
    }
    self.setTimeout = (run, delay, ...args) => {
      if (countHold && run.name === 'open' && delay > 0) {
        stats.holdWork.timers++;
        stats.holdWork.delay = delay;
        stats.holdWork.started ??= performance.now();
        return stats.holdWork.timer = nativeTimer(run, delay, ...args);
      }
      if (typeof run !== 'function') return nativeTimer(run, delay, ...args);
      if (delay === undefined || delay === 0) stats.scheduled++;
      const invoke = () => {
        if (run.name === 'open') stats.boundaries.push(!!find('mark')?.onclick);
        run(...args);
      };
      if (run.name === 'open' && !delay && (preAdopt && stats.scheduled === 1 || hold && stats.scheduled === 2)) {
        stats.resume = () => nativeTimer(() => {
          stats.tasks++;
          invoke();
        }, 0);
        return;
      }
      return nativeTimer(invoke, delay);
    };
  };
  const parse = JSON.parse;
  JSON.parse = function (source, reviver) {
    const value = parse(source, reviver);
    if (Array.isArray(value?.rows) && value.rows[0]?.label === 'Item 0') stats.decodes++;
    return value;
  };
  addEventListener('click', event => {
    const id = event.target.closest('[data-testid]')?.dataset.testid;
    stats.clicks.push([id, event.isTrusted]);
    if (dropTap && id === 'mark') event.stopImmediatePropagation();
  }, true);
  addEventListener('error', event => stats.errors.push(event.message));
  addEventListener('unhandledrejection', event => stats.errors.push(String(event.reason)));
  const send = fetch;
  self.fetch = (url, options) => {
    if (new URL(url, location.href).hostname !== 'delivery.example') return send(url, options);
    const path = new URL(url).pathname;
    if (journal) stats.markAtDispatch = find('marked').textContent;
    stats.requests.push([path, !!document.currentScript?.hasAttribute('data-exact-route-requests')]);
    stats.order.push(['transport', !!find('mark')?.onclick]);
    options.signal.addEventListener('abort', () => stats.aborts.push(path), {once: true});
    if (path === throwPath) {
      throwPath = undefined;
      new Request('http://[');
    }
    return send('/reply' + path, options).then(response => {
      const text = response.text.bind(response);
      response.text = async () => {
        const body = await text();
        stats.replies.push(path);
        return body;
      };
      return response;
    }, error => {
      stats.networkError = path;
      throw error;
    });
  };
}
function checkOrSeed(check, seed, failure) {
  if (seed) {
    expect(check).toThrow(failure);
    console.log('COLD_SHELL_SEED ' + failure);
  } else {
    check();
  }
}
const pause = 'cold=startupBoundary();';
const current = "if(!startupAccepts(entry))return;";
const earlyTake = 'launch?.take(entry.resource,request,forced,routeTop()[2])';
const journalTurn = 'if(cacheUndo){queueMicrotask(()=>turn(body));return;}';
const badStatus = 'if(reply.status<200||reply.status>=300)';
const seeds = {
  statusOnly: html => once(html, current, "if(entry.status!=='Pending')return;"),
  lateJournal: html => once(html, journalTurn, journalTurn.replace('queueMicrotask', 'setTimeout')),
  wrongEntry: html => once(html, current,
    "if(held){held.reply.then(reply=>complete(resources[entry.resource].active.capability,reply));return;}" + current),
  inline: html => once(html, pause, ''),
  cancelled: html => once(html, current, ''),
  unclaimed: html => once(html, earlyTake, earlyTake.replace('request,forced,', 'request,true,')),
  swallowed: html => once(html, current, current + 'if(held)return;'),
  doubled: html => once(html, 'const result=turn(apply(decodeReply(entry,reply)));',
    'const result=turn(apply(decodeReply(entry,reply)));turn(apply(decodeReply(entry,reply)));'),
  perEntry: html => once(once(html, 'let timer=setTimeout(open);', 'let timer=activate?setTimeout(open):0;'),
    'cold.then(()=>{', 'new Promise(done=>setTimeout(done)).then(()=>{'),
  http: html => once(html, badStatus, 'if(reply.status<200||reply.status>=600)'),
  retireEarly: html => once(html, 'launchScript.remove();', 'launchScript.remove();launch.retire();'),
  activationThrow: html => once(html, 'adopt(r,view());adoption=undefined;',
    'adopt(r,(()=>{throw Error("view preparation failed")})());adoption=false;'),
  interceptEarly: html => once(html, 'if(adoption||publishing||!r.isConnected',
    'if(publishing||!r.isConnected'),
  staleEntry: html => {
    html = once(html, 'function activate(){try{', 'const oldAddress=routeAddress(),oldRecord=current();function activate(){try{');
    html = once(html, 'function routeOpen(){const start=current();', 'function routeOpen(){const start=oldRecord;');
    return once(html, 'const d=routeURL(routeAddress(),true)', 'const d=routeURL(oldAddress,true)');
  },
  resumeTwice: html => once(once(html, 'if(timer===null||!hidden', 'if(!hidden'),
    'clearTimeout(timer);timer=null;', 'clearTimeout(timer);'),
  scrollReset: html => once(html, 'if(startupScroll!==undefined&&(!current().scroll||startupScroll))return;', ''),
  skipSavedScroll: html => once(html,
    'if(startupScroll!==undefined&&(!current().scroll||startupScroll))return;',
    'if(startupScroll!==undefined)return;'),
  windowScroll: html => once(html, 'x!==scrollX||y!==scrollY||nodes.some', 'nodes.some'),
  nodeScroll: html => once(html, '||nodes.some(([n,left,top])=>n.scrollLeft!==left||n.scrollTop!==top)', ''),
  excessScroll: html => once(html, 'n.scrollLeft!==left||n.scrollTop!==top',
    '(n.scrollLeft,n.scrollLeft)!==left||n.scrollTop!==top'),
  strictAddress: html => once(html, 'const d=routeURL(routeAddress(),true)', 'const d=routeURL(routeAddress())'),
  dropFragment: html => once(html, 'published?url:url+location.hash', 'url'),
  lostControls: html => once(html, 'controlActivate();if(controlRestored)controlSnapshot();',
    'if(!controlRestored)controlActivate();'),
  helperChild: html => once(html,
    'const children=parent===r?Array.from(parent.children).filter(n=>n.dataset.k!==undefined):parent.children;',
    'const children=parent.children;'),
  claimByKey: html => once(html, 'launch?.attach();', ''),
  guardOnPublish: html => once(html, 'record=null;if(adoption)return;if(navigationType',
    'record=null;if(!published)return;if(navigationType'),
  earlyAddress: html => once(html, 'stamp=writeRecord=()=>{};', ''),
  competingAddress: html => once(html, 'stamp=writeRecord=()=>{};',
    'writeRecord=()=>{};stamp=url=>{if(url)location.replace(url);};'),
  recordWhileHeld: html => once(html, 'stamp=writeRecord=()=>{};', 'stamp=()=>{};'),
  lostDeadline: html => once(html, 'timer=setTimeout(open,250);', 'timer=setTimeout(()=>{},250);'),
  extraHoldTimer: html => once(html, 'timer=setTimeout(open,250);',
    'timer=setTimeout(open,250);setTimeout(open,250);'),
  silentFirst: withoutStartupRefusal,
  lateClock: html => once(once(html, 'else startClock();', ''),
    'function activate(){try{', 'function activate(){try{startClock();'),
  missingExit: html => once(html, "addEventListener('pagehide',pageExit);", ''),
};
function refuseFirst(html) {
  const turn = 'function turn(body,retry){';
  return once(html, turn, turn +
    'const change=body;body=()=>{change();if(startup.refuse)throw Error("first turn refused");};');
}
function gapPublication(html) {
  // Let the browser parse and operate on the trunk document before its inline script runs.
  const start = '<script>(()=>{';
  expect(html.split(start).length - 1).toBe(1);
  const at = html.indexOf(start);
  const end = html.indexOf('</script>', at);
  const script = JSON.stringify(html.slice(at + '<script>'.length, end)).replaceAll('<', '\\u003c');
  return html.slice(0, at) + '<script>beforeActivation();startup.resume=()=>{' +
    'const script=document.createElement("script");script.textContent=' + script +
    ';document.body.append(script);};document.currentScript.remove();' + html.slice(end);
}
function beforeActivation(html, seed, countAdoption = false) {
  if (typeof seed === 'function') html = seed(html);
  else if (seed && seeds[seed]) html = seeds[seed](html);
  if (countAdoption) html = once(html, 'function activate(){try{',
    'function activate(){startup.adoption=(startup.adoption??0)+1;try{');
  return once(html, '<script>(()=>{', '<script>(()=>{beforeActivation();');
}

describe('cold shell', () => {
  let browser, output, temp;
  beforeAll(async () => {
    output = process.env.EXACT_DELIVERY_STARTUP_OUTPUT ??
      (temp = mkdtempSync(join(tmpdir(), 'exact-delivery-startup-')));
    if (temp) {
      const publish = Bun.spawn(['cargo', 'test', '-q', '-p', 'exact-static-web', '--test',
        'turn-journey', 'delivery_startup_publications'], {
        env: {...process.env, CARGO_INCREMENTAL:'0', EXACT_DELIVERY_STARTUP_OUTPUT:output},
        stdout:'inherit', stderr:'inherit',
      });
      expect(await publish.exited).toBe(0);
    }
    browser = await cdpBrowser({needs:['bfcache']});
  }, 240000);
  afterAll(async () => {
    await browser?.close();
    if (temp) rmSync(temp, {recursive:true, force:true});
  });

  async function journey(mode, {
    hold = false, preAdopt = false, path = '/', seed, leave = false, variant = '', throwPath, networkFailure, journal, historyGap, background = false, countAdoption = false,
  }, run) {
    const received = [];
    const file = path.startsWith('/arrivals/') ? 'routes/1.html' : 'index.html';
    const html = beforeActivation(readFileSync(join(output, variant, mode, file), 'utf8'), seed, countAdoption);
    const server = Bun.serve({hostname:'127.0.0.1', port:0, fetch(request) {
      const path = new URL(request.url).pathname;
      if (path.startsWith('/reply/')) {
        return new Promise(resolve => received.push({path, referrer:request.headers.get('referer'), reply(status = 200, size = 3) {
          resolve(Response.json({ok:true, rows:Array.from({length:size}, (_, id) => ({id, label:'Item ' + id}))},
            {status, headers:{'cache-control':'no-store'}}));
        }}));
      }
      const body = path === '/other'
        ? beforeActivation(readFileSync(join(output, variant, mode, 'other/index.html'), 'utf8'))
        : html;
      return new Response(body, {headers:{'content-type':'text/html'}});
    }});
    const outside = leave && Bun.serve({hostname:'127.0.0.1', port:0, fetch() {
      return new Response('<!doctype html><title>Outside page</title><p>Outside page</p>',
        {headers:{'content-type':'text/html'}});
    }});
    let foreground;
    let target;
    if (background) {
      foreground = await browser.page();
      const {targetId} = await browser.cdp.send('Target.createTarget',
        {url:'about:blank', background:true, browserContextId:browser.browserContextId});
      const {sessionId} = await browser.cdp.send('Target.attachToTarget', {targetId, flatten:true});
      await browser.cdp.send('Page.bringToFront', {}, foreground.sessionId);
      target = {targetId, sessionId};
    } else {
      target = await browser.page();
    }
    const {targetId, sessionId} = target;
    const call = (method, params = {}) => browser.cdp.send(method, params, sessionId);
    const page = {async evaluate(expression) {
      const response = await call('Runtime.evaluate', {expression, returnByValue:true, awaitPromise:true});
      if (response.exceptionDetails) throw Error(response.exceptionDetails.exception?.description ?? response.exceptionDetails.text);
      return response.result.value;
    }};
    const wait = (name, signal) => fixtureReady(page, name, signal);
    const click = async id => {
      const point = await page.evaluate(`(() => {
        const rect = ${read(id)}.getBoundingClientRect();
        return {x:rect.x + rect.width / 2, y:rect.y + rect.height / 2};
      })()`);
      for (const type of ['mousePressed', 'mouseReleased']) {
        await call('Input.dispatchMouseEvent', {type, button:'left', clickCount:1, ...point});
      }
    };
    const receipt = async index => {
      await fixtureReady({evaluate:() => received.length > index}, 'HTTP request ' + index, '');
      return received[index];
    };
    const network = message => {
      if (message.sessionId !== sessionId || message.method !== 'Fetch.requestPaused') return;
      const {requestId} = message.params;
      const fail = networkFailure;
      networkFailure = false;
      return fail
        ? call('Fetch.failRequest', {requestId, errorReason:'ConnectionFailed'})
        : call('Fetch.continueRequest', {requestId});
    };
    browser.cdp.listeners.push(network);
    try {
      await call('Page.enable');
      if (networkFailure) await call('Fetch.enable', {patterns:[{urlPattern:'*/reply/arrival/7'}]});
      await call('Page.addScriptToEvaluateOnNewDocument', {
        source:`(${observe})(${JSON.stringify({hold, preAdopt, dropTap:seed === 'tap', throwPath, journal, historyGap})})`,
      });
      await call('Page.navigate', {url:new URL(path, server.url).href});
      await wait(preAdopt ? 'held adoption task' : 'shell click handler',
        preAdopt ? '!!startup.resume' : `!!${read('mark')}?.onclick`);
      if (hold && !background) await wait('held transport task', '!!startup.resume');
      if (outside) await page.evaluate(`{
        const exit = document.createElement('a');
        exit.href = ${JSON.stringify(outside.url.href)};
        exit.dataset.testid = 'exit';
        exit.textContent = 'Outside page';
        exit.style.cssText = 'position:fixed;right:0;top:0;z-index:2147483647';
        document.documentElement.append(exit);
      }`);
      const settle = () => page.evaluate('new Promise(done=>requestAnimationFrame(()=>requestAnimationFrame(done)))');
      const result = await run({page, received, wait, click, receipt, settle, call, address:server.url});
      if (seed !== 'activationThrow' && seed !== 'interceptEarly') {
        expect(await page.evaluate('startup.errors')).toEqual([]);
      }
      return result;
    } finally {
      browser.cdp.listeners.splice(browser.cdp.listeners.indexOf(network), 1);
      for (const request of received) request.reply();
      await browser.cdp.send('Target.closeTarget', {targetId});
      if (foreground) await browser.cdp.send('Target.closeTarget', {targetId:foreground.targetId});
      server.stop(true);
      if (outside) outside.stop(true);
    }
  }

  async function platformJourney(engine, mode, {
    variant = 'inputs', path = '/', seed, hold, historyGap, fakeClock, dropKeys, holdReply,
    gap, cold, holdNavigation, outsideFirst, countScroll, countAdoption, countHold, observeHold,
  }, run) {
    const file = path.startsWith('/arrivals/') ? 'routes/1.html' : 'index.html';
    const product = name => readFileSync(join(output, variant, mode, name), 'utf8');
    const baseline = gap && process.env.EXACT_STARTUP_BASELINE;
    let publication = ['refuseFirst', 'silentFirst'].includes(seed) ? refuseFirst(product(file)) : product(file);
    if (countHold) {
      const first = "if(turn(()=>{})==='CommitRefused')throw turn.error;";
      publication = once(publication, first, first + 'writeRecord({holdWitness:true});');
    }
    const html = baseline === 'trunk' && !cold
      ? gapPublication(publication) : beforeActivation(publication, seed, countAdoption);
    const replies = [];
    let departure, nativeRequest;
    const server = Bun.serve({hostname:'127.0.0.1', port:0, idleTimeout:30, fetch(request) {
      const pathname = new URL(request.url).pathname;
      if (pathname === '/departure') return request.json().then(record => {
        departure = record;
        return new Response();
      });
      if (pathname.startsWith('/reply/')) {
        const response = Response.json({rows:[{id:0,label:'Item 0'},{id:1,label:'Item 1'},{id:2,label:'Item 2'}]});
        if (!holdReply) return response;
        return new Promise(resolve => replies.push(() => resolve(response)));
      }
      if (pathname === '/outside') return new Response('<p>Outside</p>', {headers:{'content-type':'text/html'}});
      const body = pathname === '/other' ? beforeActivation(product('other/index.html')) : html;
      const document = new Response(body, {headers:{'content-type':'text/html'}});
      if (holdNavigation && pathname === '/other') return new Promise(resolve => {
        nativeRequest = (status = 200) => resolve(status === 200 ? document : new Response(null, {status}));
      });
      return document;
    }});
    const options = gap && engine === 'chromium' ? {ignoreDefaultArgs:['--hide-scrollbars']} : {};
    let using, deadline;
    try {
      using = await suiteBrowser(engine, options);
      const page = await using.newPage({viewport:{width:500,height:700}});
      if (gap) page.setDefaultTimeout(6000);
      await page.addInitScript(observe, {
        preAdopt:!cold && baseline !== 'trunk', hold, historyGap, fakeClock, dropKeys, countScroll, countHold:countHold || observeHold,
      });
      if (cold) await page.addInitScript('globalThis.exactSessionCold=true');
      if (outsideFirst) await page.goto(new URL('/outside', server.url).href);
      await page.goto(new URL(path, server.url).href);
      if (!cold) await page.waitForFunction('!!startup.resume');
      const wait = (name, signal) => fixtureReady(page, name, signal);
      const frames = () => page.evaluate('new Promise(done=>requestAnimationFrame(()=>requestAnimationFrame(done)))');
      const journey = run({page, wait, frames, address:server.url,
        nativeRequest:async () => {
          await fixtureReady({evaluate:() => !!nativeRequest}, 'native navigation request', '');
          const answer = nativeRequest;
          return status => {
            nativeRequest = undefined;
            answer(status);
          };
        },
        departure:async () => {
          await fixtureReady({evaluate:() => !!departure}, 'native pagehide witness', '');
          return departure;
        }});
      // Raw input has no Playwright timeout. Unwind here before Bun times out the test.
      const result = await (holdNavigation ? Promise.race([journey, new Promise((_, reject) => {
        deadline = setTimeout(() => reject(Error('held navigation journey stalled')), 8000);
      })]) : journey);
      if (!holdNavigation && !['activationThrow', 'refuseFirst', 'silentFirst'].includes(seed)) {
        expect(await page.evaluate('startup.errors')).toEqual([]);
      }
      return result;
    } finally {
      clearTimeout(deadline);
      nativeRequest?.(204);
      for (const reply of replies) reply();
      try { await using?.close(); } finally { server.stop(true); }
    }
  }

  const engines = ['chromium', 'firefox', ...(process.platform === 'darwin' ? ['webkit'] : [])];
  for (const engine of engines) for (const mode of modes) {
    const gap = (options, run) => platformJourney(engine, mode, {gap:true, variant:'gap', ...options}, run);
    const gapSeeds = (...seeds) => process.env.EXACT_STARTUP_BASELINE ? [undefined] : [undefined, ...seeds];
    const probe = async (options, names, run) => {
      for (const seed of gapSeeds(...names)) {
        await gap({...options, seed:seed ?? options.seed}, page => run({...page, seed}));
      }
    };

    test(`${engine} ${mode} gap opens the current fragment leniently`, () =>
      probe({path:'/?undeclared=1'}, ['strictAddress', 'dropFragment'], async ({page, frames, seed}) => {
        await page.getByTestId('away').evaluate(node => node.href = '?undeclared=1#target');
        await page.getByTestId('away').evaluate(node => node.click());
        await page.waitForURL(url => url.hash === '#target');
        await page.evaluate('startup.resume()');
        await frames();
        const live = await page.evaluate(`!!${read('mark')}?.onclick`);
        checkOrSeed(() => expect(live, 'the fragment route activates').toBe(true), seed === 'strictAddress', 'the fragment route activates');
        if (seed === 'strictAddress') return;
        const hash = await page.evaluate('location.hash');
        checkOrSeed(() => expect(hash, 'the fragment survives adoption').toBe('#target'), seed === 'dropFragment', 'the fragment survives adoption');
        if (seed) return;
        await page.getByTestId('mark').evaluate(node => node.click());
        expect(await page.getByTestId('marked').textContent()).toBe('1');
      }), 30000);

    test(`${engine} ${mode} gap opens the full Forward record and keeps its middle visit`, () =>
      probe({}, ['staleEntry'], async ({page, wait, seed}) => {
        await page.evaluate('startup.resume()');
        await wait('live route', `!!${read('mark')}?.onclick`);
        await page.getByTestId('middle').evaluate(node => node.click());
        await page.getByTestId('keep').evaluate(node => node.click());
        await page.getByTestId('end').evaluate(node => node.click());
        const records = await page.evaluate(() => navigation.entries().filter(e => e.getState()?.router)
          .map(e => [new URL(e.url).pathname, e.getState()]));
        const stack = records.at(-1)[1].router.tabs[0][1];
        expect(stack.map(row => row[2])).toEqual(['/', '/middle', '/end']);
        expect(records.at(-1)[1].kept[stack[1][0]]).toEqual([1]);
        await page.goto(new URL('/', page.url()).href);
        await page.waitForFunction('!!startup.resume');
        await page.evaluate(records => {
          history.replaceState(null, '', records[0][0]);
          navigation.updateCurrentEntry({state:records[0][1]});
          for (const [address, state] of records.slice(1)) {
            history.pushState(null, '', address);
            navigation.updateCurrentEntry({state});
          }
          history.go(-2);
        }, records);
        await page.waitForURL(url => url.pathname === '/');
        for (const path of ['/middle', '/end']) {
          await page.evaluate('history.forward()');
          await page.waitForURL(url => url.pathname === path);
        }
        await page.evaluate('startup.resume()');
        await wait('adopted Forward record', `!!${read('back')}?.onclick`);
        const after = await page.evaluate(() => navigation.currentEntry.getState().router.tabs[0][1]);
        checkOrSeed(() => expect(after.map(row => row[2]), 'the last entry keeps every visit').toEqual(['/', '/middle', '/end']),
          seed, 'the last entry keeps every visit');
        if (seed) return;
        await page.getByTestId('back').evaluate(node => node.click());
        await page.waitForURL('**/middle');
        expect(await page.locator('[data-testid=kept]:not([inert] *)').textContent(), 'Back restores the kept middle visit').toBe('1');
      }), 30000);

    test(`${engine} ${mode} gap preserves the focused keyed input across helper parsing`, () =>
      probe({}, ['helperChild'], async ({page, wait, seed}) => {
        const draft = page.getByTestId('kept-input');
        await draft.focus();
        await draft.press('X');
        const value = await draft.inputValue();
        expect(value).toBe('X');
        const node = await draft.elementHandle();
        await page.evaluate('startup.resume()');
        await wait('live keyed input', `!!${read('kept-input')}?.oninput`);
        const focus = await node.evaluate(n => n === document.activeElement);
        checkOrSeed(() => expect(focus, 'the same keyed input stays focused').toBe(true), seed, 'the same keyed input stays focused');
        if (!seed) expect(await draft.inputValue(), 'the typed value stays in that input').toBe(value);
      }), 30000);

    for (const [variant, lowering, mutations] of [
      ['restored-control', 'managed', ['lostControls']],
      ['gap', 'text-only', ['lostControls']],
    ]) test(`${engine} ${mode} gap reads a restored ${lowering} bound input once`, () =>
      probe({variant}, mutations, async ({page, wait, address, seed}) => {
        const draft = page.getByTestId('draft');
        await draft.fill('from history');
        const identity = await page.evaluate('startup.identity');
        await page.goto(new URL('/outside', address).href);
        await page.goBack();
        expect(await page.evaluate('startup.identity')).not.toBe(identity);
        expect(await page.evaluate("performance.getEntriesByType('navigation')[0].type")).toBe('back_forward');
        await wait('pageshow on the recreated document', 'startup.shown.length === 1');
        expect(await draft.inputValue(), 'the browser restored the input before adoption').toBe('from history');
        await page.evaluate('startup.resume()');
        await wait('adopted input', `!!${read('draft')}?.oninput`);
        expect(await page.getByTestId('restore-check').count(), 'the fixture selects its authored controls')
          .toBe(lowering === 'managed' ? 1 : 0);
        const value = await draft.inputValue();
        const restores = await page.getByTestId('restores').textContent();
        const check = () => expect([value, restores], 'adoption delivers the restored value once')
          .toEqual(['from history', '1']);
        checkOrSeed(check, seed, 'adoption delivers the restored value once');
      }), 30000);

    test(`${engine} ${mode} gap matches the launch entry id after replaceState`, () =>
      probe({variant:'pending', path:'/arrivals/7'}, ['claimByKey'], async ({page, wait, seed}) => {
        await wait('launch reply', 'startup.replies.length === 1');
        const identity = await page.evaluate(() => {
          const {key, id} = navigation.currentEntry;
          history.replaceState(null, '', location.href);
          return [navigation.currentEntry.key === key, navigation.currentEntry.id !== id];
        });
        expect(identity).toEqual([true, true]);
        await page.evaluate('startup.resume()');
        await wait('accepted replacement reply', `!!${read('row-2')}`);
        const replies = await page.evaluate('[startup.requests,startup.decodes,startup.aborts]');
        checkOrSeed(() => expect(replies, 'only the new entry claims its reply')
          .toEqual([[['/arrival/7', true], ['/arrival/7', false]], 1, ['/arrival/7']]), seed, 'only the new entry claims its reply');
      }), 30000);

    test(`${engine} ${mode} gap reports a refused first turn and leaves the page baked`, () =>
      probe({seed:'refuseFirst'}, ['silentFirst'], async ({page, frames, seed}) => {
        const main = await page.locator('main').textContent();
        await page.evaluate('navigation.updateCurrentEntry({state:{host:1}});startup.refuse=true;startup.resume()');
        await frames();
        const errors = await page.evaluate('startup.errors.map(error=>error.split(": ").at(-1))');
        checkOrSeed(() => expect(errors, 'a refused first turn reports its error').toEqual(['first turn refused']),
          seed, 'a refused first turn reports its error');
        if (mode === 'development') expect(await page.evaluate('document.body.exact.verdict')).toBe('CommitRefused');
        expect(await page.locator('main').textContent()).toBe(main);
        expect(await page.evaluate(`[!!${read('mark')}?.onclick, navigation.currentEntry.getState()]`))
          .toEqual([false, {host:1}]);
      }), 30000);

    for (const move of ['keyboard', 'scrollbar', 'fragment', 'unchanged']) {
      test(`${engine} ${mode} gap keeps saved-entry ${move === 'scrollbar' ? 'scroller' : move} scroll`, () =>
        probe({}, {scrollbar:['nodeScroll', 'scrollReset'], unchanged:['skipSavedScroll']}[move] ?? ['windowScroll'], async ({page, wait, frames, seed}) => {
          await page.evaluate('startup.resume()');
          await wait('live route', `!!${read('mark')}?.onclick`);
          await page.evaluate(`scrollTo({top:50,behavior:'instant'});${read('scroller')}.scrollTop=22`);
          await page.getByTestId('middle').evaluate(node => node.click());
          const saved = await page.evaluate(() => navigation.entries().find(e => new URL(e.url).pathname === '/').getState());
          expect(saved.scroll.window).toEqual([0, 50]);
          expect(saved.scroll.nodes.some(([, , y]) => y === 22)).toBe(true);
          await page.evaluate(record => sessionStorage.setItem('startup-record', JSON.stringify(record)), saved);
          await page.goto(new URL('/', page.url()).href);
          await wait('baked saved entry awaiting adoption', '!!startup.resume');
          const position = () => page.evaluate(`[scrollY,${read('scroller')}.scrollTop]`);
          if (move === 'keyboard') {
            await page.keyboard.press('PageDown');
            await page.waitForFunction('scrollY > 100');
            await page.evaluate(stableScroll);
          } else if (move === 'scrollbar') {
            await page.addStyleTag({content:
              '[data-testid=scroller]{scrollbar-gutter:stable;scrollbar-width:auto}' +
              '[data-testid=scroller]::-webkit-scrollbar{width:16px}' +
              '[data-testid=scroller]::-webkit-scrollbar-thumb{background:#454545}'});
            await frames();
            const scroller = page.getByTestId('scroller');
            const {x, y, width} = await scroller.boundingBox();
            const gutter = await scroller.evaluate(node => node.offsetWidth - node.clientWidth);
            if (gutter) {
              const track = x + width - gutter / 2;
              await page.mouse.move(track, y + 4);
              await page.mouse.down();
              await page.mouse.move(track, y + 45, {steps:8});
              await page.mouse.up();
            } else {
              expect(engine, 'Chromium exposes the native scrollbar track').not.toBe('chromium');
              await scroller.evaluate(node => {node.tabIndex = -1; node.focus({preventScroll:true});});
              await page.keyboard.press('PageDown');
            }
            await wait('trusted input moves the baked scroller past its saved offset', `${read('scroller')}.scrollTop > 22`);
            await scroller.evaluate(stableScroll);
          } else if (move === 'fragment') {
            await page.getByTestId('away').evaluate(node => {node.href = '#target'; node.click();});
            await page.waitForURL(url => url.hash === '#target');
            await wait('the fragment moves the baked window', 'scrollY > 100');
          }
          await frames();
          if (move === 'fragment') await page.evaluate(record => navigation.updateCurrentEntry({state:record}), saved);
          const before = await position();
          if (move === 'scrollbar') expect(before[0], 'only the element moved').toBe(0);
          await page.evaluate('startup.resume()');
          await wait('adopted saved entry', `!!${read('mark')}?.onclick`);
          await frames();
          const after = await position();
          if (move === 'unchanged') {
            expect(before).toEqual([0, 0]);
            checkOrSeed(() => expect(after, 'adoption restores an unmoved saved entry').toEqual([50, 22]),
              seed, 'adoption restores an unmoved saved entry');
          } else {
            const axis = move === 'scrollbar' ? 1 : 0;
            checkOrSeed(() => expect(after[axis], 'adoption keeps the moved saved-entry position').toBe(before[axis]),
              seed, 'adoption keeps the moved saved-entry position');
            if (seed === 'scrollReset') expect(after[axis]).toBe(22);
          }
        }), 30000);
    }

    const pendingDocumentUnavailable = engine === 'chromium' && process.platform === 'darwin';
    const beginNavigation = async ({page, wait, nativeRequest}) => {
      const identity = await page.evaluate('startup.identity');
      await page.evaluate(`navigation.addEventListener('navigate', event=>{
        if(!event.destination.sameDocument) startup.signal=event.signal;
      })`);
      await page.getByTestId('away').click({noWaitAfter:true});
      const answer = await nativeRequest();
      await wait('native navigate signal', '!!startup.signal');
      return {answer, identity};
    };
    const resume = page => page.evaluate('new Promise(done=>{startup.resume();setTimeout(done,20)})');
    const isLive = `!!${read('mark')}?.onclick`;
    const liveWithin = async (page, timeout = 1250) => {
      try {
        await page.waitForFunction(isLive, undefined, {timeout, polling:10});
        return true;
      } catch (error) {
        if (error.name !== 'TimeoutError') throw error;
        return false;
      }
    };
    const address = page => page.evaluate(`[location.search, navigation.currentEntry.getState()??null, startup.errors]`);
    firstCaptureTests({engine, mode, gap, beginNavigation, resume, isLive, liveWithin, output:()=>output});
    const nativeOutcomes = ['finishes', 'stops', 'returns 204'];
    if (engine === 'chromium') for (const outcome of nativeOutcomes) {
      // A provisional navigation blocks driver evaluation. The current
      // document can still send its observations from its own tasks.
      test.skipIf(pendingDocumentUnavailable || !!process.env.EXACT_STARTUP_BASELINE)(
        `${engine} ${mode} gap native navigation ${outcome} without adoption racing it`, () =>
          gap({path:'/?b=2&a=1', holdNavigation:true, countAdoption:true},
            async ({page, nativeRequest}) => {
              const reports = [];
              await page.exposeFunction('nativeHoldReport', row => { reports.push(row); });
              await page.evaluate(`navigation.addEventListener('navigate', event=>{
                if(event.destination.sameDocument)return;
                const report=()=>nativeHoldReport([
                  !!${read('mark')}?.onclick,location.search,navigation.currentEntry.getState()??null,
                  event.signal.aborted,startup.errors,startup.adoption??0
                ]);
                startup.resume();
                setTimeout(()=>{report();if(${JSON.stringify(outcome)}==='stops')window.stop();},20);
                setTimeout(report,400);
              })`);
              await page.getByTestId('away').click({noWaitAfter:true});
              const answer = await nativeRequest();
              const report = index => fixtureReady({evaluate:() => reports.length > index}, 'native hold report', '');
              await report(0);
              expect(reports[0]).toEqual([false, '?b=2&a=1', null, false, [], 0]);
              if (outcome === 'returns 204') answer(204);
              await report(1);
              const [live, search, state, aborted, errors, adoptions] = reports[1];
              expect([live, errors, adoptions]).toEqual([true, [], 1]);
              if (aborted) expect(search).toBe('?a=1&b=2');
              else expect([search, state]).toEqual(['?b=2&a=1', null]);
              if (outcome === 'finishes') {
                answer();
                await page.waitForURL('**/other');
              }
            }), 30000);
    }
    if (engine !== 'chromium') for (const outcome of [...nativeOutcomes, 'pointer', 'key']) {
      const finishes = outcome === 'finishes';
      const input = outcome === 'pointer' || outcome === 'key';
      const key = outcome === 'key', event = key ? 'keydown' : 'pointerdown';
      const observeHold = engine === 'webkit' && finishes;
      const mutations = finishes && engine === 'firefox' ? ['earlyAddress', 'competingAddress']
        : observeHold || outcome === 'returns 204' && engine === 'firefox' ? ['lostDeadline'] : [];
      test.skipIf(!!process.env.EXACT_STARTUP_BASELINE)(
        `${engine} ${mode} gap native navigation ${outcome} without adoption racing it`, () =>
          probe({path:'/?b=2&a=1', holdNavigation:true, countAdoption:true, observeHold}, mutations,
            async ({page, wait, nativeRequest, seed}) => {
              const {answer, identity} = await beginNavigation({page, wait, nativeRequest});
              if (input) await page.evaluate(`addEventListener('${event}', e=>{
                if(e.isTrusted)startup.press=[${isLive}];
              },true)`);
              await resume(page);
              expect(await page.evaluate(isLive), 'the navigation holds adoption at first').toBe(false);
              expect(await address(page)).toEqual(['?b=2&a=1', null, []]);
              if (outcome === 'stops') await page.evaluate('window.stop()');
              if (outcome === 'returns 204') answer(204);
              if (input) {
                await page.evaluate(`{
                  dispatchEvent(new ${key ? 'KeyboardEvent' : 'PointerEvent'}('${event}'));
                  addEventListener('${event}',()=>startup.press?.push(${isLive}),true);
                }`);
                expect(await page.evaluate(isLive), 'synthetic input leaves the document held').toBe(false);
                if (key) await page.keyboard.press('Shift');
                // WebKit acknowledges the move when the click also sends the press.
                else if (engine === 'webkit') await page.mouse.click(3, 3);
                else {
                  await page.mouse.move(3, 3);
                  await page.mouse.down();
                  await page.mouse.up();
                }
                expect(await page.evaluate('startup.press'), 'trusted input adopts in the input task').toEqual([false, true]);
              }
              if (seed === 'competingAddress') {
                await fixtureReady({evaluate:() => new URL(page.url()).search === '?a=1&b=2'},
                  'competing canonical entry', '');
                expect(await page.evaluate('startup.identity')).not.toBe(identity);
                answer();
                await expect(page.waitForURL('**/other', {timeout:1000}),
                  'a competing canonical navigation cancels the slow navigation').rejects.toThrow('Timeout');
                console.log('COLD_SHELL_SEED a competing canonical navigation cancels the slow navigation');
                return;
              }
              const live = await liveWithin(page);
              checkOrSeed(() => expect(live, 'a shown document adopts after the hold').toBe(true),
                seed === 'lostDeadline', 'a shown document adopts after the hold');
              if (seed === 'lostDeadline') {
                expect(await page.evaluate('[startup.signal.aborted,startup.errors]')).toEqual([false, []]);
                return;
              }
              if (observeHold) expect(await page.evaluate('startup.holdWork.delay'), 'held timer delay').toBe(250);
              const aborted = await page.evaluate('startup.signal.aborted');
              if (engine === 'webkit' && (finishes || input)) expect(aborted, 'native navigation stays pending').toBe(false);
              if (!finishes && !input) console.info('COLD_SHELL_NAVIGATION', {engine, mode, outcome, aborted});
              if (aborted) expect(new URL(page.url()).search).toBe('?a=1&b=2');
              else {
                const entry = await address(page);
                checkOrSeed(() => expect(entry, 'fallback leaves the browser entry untouched')
                  .toEqual(['?b=2&a=1', null, []]), seed === 'earlyAddress', 'fallback leaves the browser entry untouched');
              }
              expect(await page.evaluate('[startup.identity,startup.adoption]')).toEqual([identity, 1]);
              expect(await page.getByTestId('query').textContent()).toBe('1|2');
              if (finishes || input) {
                answer();
                await page.waitForURL('**/other');
                expect(await page.evaluate('startup.identity')).not.toBe(identity);
              } else {
                await page.getByTestId('mark').evaluate(node => node.click());
                expect(await page.getByTestId('marked').textContent()).toBe('1');
                await page.getByTestId('middle').evaluate(node => node.click());
                await page.waitForURL('**/middle');
                expect(await page.evaluate('navigation.currentEntry.getState().router.stack.at(-1)[2]')).toBe('/middle');
              }
            }), 30000);
    }

    if (mode === 'development' && engine === 'firefox' && !process.env.EXACT_STARTUP_BASELINE) {
      test('firefox development gap hold work stays constant across retained scrollers', async () => {
        for (const [size, seed] of [[0], [8], [64], [64, 'extraHoldTimer'], [64, 'recordWhileHeld']]) {
          for (const held of seed ? [true] : [false, true]) {
            await gap({variant:size ? `scrollers-${size}` : '', holdNavigation:held, countHold:true, seed},
              async ({page, wait, nativeRequest}) => {
                if (held) await beginNavigation({page, wait, nativeRequest});
                await page.evaluate('startup.resume()');
                expect(await liveWithin(page)).toBe(true);
                const {timers, cleared, added, removed, elapsed} = await page.evaluate('startup.holdWork');
                console.info('COLD_SHELL_HOLD_WORK', {size, held, seed, timers, cleared, added, removed, elapsed});
                checkOrSeed(() => expect([timers, cleared, added, removed], 'hold work stays bounded')
                  .toEqual(held ? [1, 1, 2, 2] : [0, 0, 0, 0]), seed === 'extraHoldTimer', 'hold work stays bounded');
                const marked = await page.evaluate('navigation.currentEntry.getState()?.holdWitness === true');
                checkOrSeed(() => expect(marked, 'the held first turn leaves the entry untouched').toBe(!held),
                  seed === 'recordWhileHeld', 'the held first turn leaves the entry untouched');
              });
          }
        }
      }, 30000);
    }

    if (mode === 'development') test(`${engine} development gap guards never set for a cold session`, () =>
      probe({cold:true, historyGap:true}, ['guardOnPublish'], async ({page, frames, seed}) => {
        const identity = await page.evaluate('startup.identity');
        await page.evaluate('history.back()');
        await page.waitForURL('**/other');
        await frames();
        const pane = await page.evaluate(`!!${read('other-pane')}`);
        checkOrSeed(() => expect(pane, 'the cold session observes Back').toBe(true), seed, 'the cold session observes Back');
        if (seed) return;
        const color = await page.getByTestId('mark').evaluate(mark => {
          const style = (mark.getAttribute('style') || '') + 'color:rgb(1, 2, 3);';
          document.body.sessionHost.setTokens({[mark.dataset.site]:style}, []);
          return getComputedStyle(mark).color;
        });
        expect(color).toBe('rgb(1, 2, 3)');
        expect(new URL(page.url()).pathname, 'the first edit keeps the current address').toBe('/other');
        expect(await page.evaluate('[startup.identity,startup.scheduled]')).toEqual([identity, 0]);
        await page.getByTestId('away').evaluate(node => node.href = '/');
        await page.getByTestId('away').click();
        await page.waitForURL(url => url.pathname === '/');
        expect(await page.evaluate('startup.identity'), 'the link stays in the cold session').toBe(identity);
      }), 30000);

    if (mode === 'development' && !process.env.EXACT_STARTUP_BASELINE) {
      test(`${engine} development counts one scroller observation per stage`, async () => {
        for (const size of [8, 64]) {
          await probe({variant:`scrollers-${size}`, countScroll:true}, ['excessScroll'], async ({page, wait, seed}) => {
            expect(await page.getByTestId(/^count-scroll-/).count()).toBe(size);
            expect(await page.evaluate('startup.offsets'), 'task 1 reads both offsets of each baked scroller once').toBe(size * 2);
            await page.evaluate('startup.resume()');
            await wait('adopted scrollers', `!!${read('mark')}?.onclick`);
            const {offsets, elapsed} = await page.evaluate('({offsets:startup.offsets,elapsed:performance.now()-startup.activationAt})');
            checkOrSeed(() => expect(offsets, 'task 2 reads both offsets of each unchanged scroller once').toBe(size * 4),
              seed, 'task 2 reads both offsets of each unchanged scroller once');
            if (!seed) console.log('COLD_SCROLLER_WORK ' + JSON.stringify({engine, size, offsets, elapsed}));
          });
        }
      }, 30000);
    }

    test(`${engine} ${mode} keeps platform input during held adoption`, async () => {
      for (const seed of [undefined, 'earlyKeys']) {
        await platformJourney(engine, mode, {seed, dropKeys:seed === 'earlyKeys'}, async ({page, wait, frames}) => {
          await page.getByTestId('tab-first').focus();
          await page.keyboard.press('ArrowRight');
          const focus = await page.evaluate('document.activeElement.dataset.testid');
          checkOrSeed(() => expect(focus, 'early tab key moves focus').toBe('tab-second'),
            seed === 'earlyKeys', 'early tab key moves focus');
          await page.getByTestId('tab-second').focus();
          await page.keyboard.press('Enter');
          await page.getByTestId('key').focus();
          await page.keyboard.press('A');
          expect(await page.getByTestId('marked').textContent()).toBe('0');
          expect(await page.getByTestId('last-key').textContent()).toBe('none');
          expect(await page.evaluate('startup.clicks')).toEqual([['tab-second', true]]);
          await page.setViewportSize({width:412,height:700});
          const scroller = page.getByTestId('scroller');
          const width = await scroller.evaluate(node => node.clientWidth);
          await scroller.hover();
          await page.mouse.wheel(0, 100);
          await wait('baked scroll position', `${read('scroller')}.scrollTop > 0`);
          const position = await scroller.evaluate(node => node.scrollTop);
          await page.evaluate('startup.resume()');
          await wait('settled reply', `!!${read('row-2')}`);
          await frames();
          expect(await scroller.evaluate(node => [node.clientWidth, node.scrollTop]), 'adoption retains native scroll and size')
            .toEqual([width, position]);
          expect(await page.getByTestId('authored-marker').textContent()).toBe('startupBoundary(activate)');
          expect(await page.getByTestId('marked').textContent()).toBe('0');
          await page.getByTestId('key').focus();
          await page.keyboard.press('B');
          expect(await page.getByTestId('last-key').textContent()).toBe('B');
          await page.getByTestId('mark').click();
          expect(await page.getByTestId('marked').textContent()).toBe('1');
          await wait('real app timer', `Number(${read('elapsed')}.textContent) >= 300`);
          expect(await page.evaluate('startup.scheduled')).toBe(2);
        });
      }
    }, 25000);
    test(`${engine} ${mode} samples the clock before adoption and arms after it`, async () => {
      for (const seed of [undefined, 'lateClock']) await platformJourney(engine, mode, {seed, fakeClock:true}, async ({page, wait}) => {
        expect(await page.evaluate('startup.peakWakes')).toBe(0);
        await page.evaluate('startup.clockNow=600;startup.resume()');
        await wait('live clock registration', 'startup.wakes.size > 0');
        const delay = await page.evaluate(() => {
          const wake = startup.wakes.values().next().value;
          startup.wakes.delete(wake);
          startup.clockNow = 900;
          wake.run();
          return wake.delay;
        });
        expect(delay, 'live clock delay').toBe(300);
        const elapsed = Number(await page.getByTestId('elapsed').textContent());
        expect(await page.evaluate('startup.peakWakes'), 'at most one clock registration is live').toBe(1);
        checkOrSeed(() => expect(elapsed, 'elapsed uses the setup origin').toBe(800),
          seed, 'elapsed uses the setup origin');
        if (seed) expect(elapsed).toBe(300);
      });
    }, 25000);
    test(`${engine} ${mode} keeps native navigation during held adoption`, async () => {
      await platformJourney(engine, mode, {historyGap:true}, async ({page, wait}) => {
        const identity = await page.evaluate('startup.identity');
        await page.evaluate('history.back()');
        await page.waitForURL('**/other');
        expect(await page.evaluate(`[startup.identity, !!${read('mark')}.onclick]`)).toEqual([identity, false]);
        await page.evaluate('startup.resume()');
        await wait('adopted Back destination', `!!${read('other-pane')}`);
        expect(await page.evaluate('startup.requests')).toEqual([]);
      });
      await platformJourney(engine, mode, {seed:'activationThrow'}, async ({page, wait}) => {
        const before = await page.locator('main').evaluate(node => node.outerHTML);
        await page.evaluate('startup.resume()');
        await wait('view preparation error', "startup.errors.some(error=>error.includes('view preparation failed'))");
        expect(await page.locator('main').evaluate(node => node.outerHTML)).toBe(before);
        const identity = await page.evaluate('startup.identity');
        await page.getByTestId('away').click();
        await page.waitForURL('**/other');
        await wait('baked linked destination', `!!${read('other-pane')}`);
        expect(await page.evaluate('startup.identity')).not.toBe(identity);
      });
    }, 25000);

    test(`${engine} ${mode} applies a reply buffered before adoption after transport resumes`, async () => {
      await platformJourney(engine, mode, {variant:'pending', path:'/arrivals/7', hold:true}, async ({page, wait}) => {
        await wait('launch body', 'startup.replies.length === 1');
        expect(await page.evaluate(`[startup.decodes, !!${read('row-0')}]`)).toEqual([0, false]);
        await page.evaluate('startup.resume()');
        await wait('held transport', 'startup.scheduled === 2');
        expect(await page.evaluate(`[startup.decodes, !!${read('row-0')}]`)).toEqual([0, false]);
        await page.evaluate('startup.resume()');
        await wait('accepted reply', `!!${read('row-2')}`);
        expect(await page.evaluate('[startup.decodes,startup.aborts,startup.requests]'))
          .toEqual([1, [], [['/arrival/7', true]]]);
      });
    }, 25000);
  }

  for (const mode of modes) {
    test(`${mode} retires an unclaimed launch GET when the waiting document leaves`, async () => {
      for (const seed of [undefined, 'missingExit']) {
        await platformJourney('chromium', mode, {variant:'pending', path:'/arrivals/7', holdReply:true, seed},
          async ({page, departure}) => {
            await page.evaluate(() => addEventListener('pagehide', event => {
              navigator.sendBeacon('/departure', JSON.stringify([
                event.persisted, startup.scheduled, startup.aborts, startup.decodes,
              ]));
            }));
            await page.getByTestId('away').click();
            await page.waitForURL('**/other');
            const receipt = await departure();
            expect(receipt.slice(0, 2)).toEqual([false, 1]);
            expect(receipt[3]).toBe(0);
            checkOrSeed(() => expect(receipt[2], 'departing launch signal aborts').toEqual(['/arrival/7']),
              seed, 'departing launch signal aborts');
          });
      }
    }, 25000);

    test(`${mode} keeps a trusted press on the baked control in the browser`, async () => {
      await journey(mode, {preAdopt:true, variant:'pending'}, async ({page, click, received, receipt, wait}) => {
        expect(await page.evaluate(`!!${read('mark')}.onclick`), 'baked control has no live action').toBe(false);
        await click('mark');
        expect(await page.evaluate(`[${read('marked')}.textContent, startup.clicks]`)).toEqual(['0', [['mark', true]]]);
        expect(received).toHaveLength(0);
        await page.evaluate('startup.resume()');
        (await receipt(0)).reply();
        await wait('first reply', `!!${read('row-2')}`);
        expect(await page.evaluate(`${read('marked')}.textContent`)).toBe('0');
        await click('mark');
        expect(await page.evaluate(`${read('marked')}.textContent`)).toBe('1');
      });
    }, 25000);

    test(`${mode} follows a native link during held adoption`, async () => {
      for (const seed of [undefined, 'interceptEarly']) {
        await journey(mode, {preAdopt:true, seed}, async ({page, click, received, wait, settle}) => {
          const identity = await page.evaluate('startup.identity');
          await click('away');
          if (!seed) await wait('native destination', "location.pathname === '/other'");
          await settle();
          const loaded = await page.evaluate(`[location.pathname, startup.identity !== '${identity}', !!${read('other-pane')}]`);
          checkOrSeed(() => expect(loaded, 'browser loaded the linked document').toEqual(['/other', true, true]),
            seed, 'browser loaded the linked document');
          expect(received).toHaveLength(0);
        });
      }
    }, 25000);

    test(`${mode} reconciles native Back on the first turn after held adoption`, async () => {
      for (const seed of [undefined, 'staleEntry']) {
        await journey(mode, {preAdopt:true, seed, historyGap:true}, async ({page, received, wait, settle}) => {
          await page.evaluate('history.back()');
          await wait('native back location', "location.pathname === '/other'");
          expect(await page.evaluate(`[!!${read('mark')}.onclick, !!${read('collection')}]`)).toEqual([false, true]);
          await page.evaluate('startup.resume()');
          await wait('accepted shell', `!!${read('mark')}?.onclick`);
          await settle();
          const location = await page.evaluate(`[location.pathname, !!${read('other-pane')}]`);
          checkOrSeed(() => expect(location, 'first turn accepts the traversed entry').toEqual(['/other', true]),
            seed, 'first turn accepts the traversed entry');
          if (!seed) expect(received).toHaveLength(0);
        });
      }
    }, 25000);

    test(`${mode} resumes held adoption once on a persisted Back`, async () => {
      for (const seed of [undefined, 'resumeTwice']) {
        await journey(mode, {preAdopt:true, leave:true, seed, variant:'pending', countAdoption:true},
          async ({page, received, click, wait, receipt, settle}) => {
            const identity = await page.evaluate('startup.identity');
            await click('exit');
            await wait('outside document', 'document.title === "Outside page"');
            expect(received).toHaveLength(0);
            await page.evaluate('history.back()');
            await wait('original document showed', 'startup.shown.includes(true)');
            expect(await page.evaluate('startup.identity')).toBe(identity);
            expect(await page.evaluate('startup.exited')).toBe(true);
            (await receipt(0)).reply();
            await wait('adopted reply', `!!${read('row-2')}`);
            await page.evaluate('startup.resume()');
            await settle();
            const scheduled = await page.evaluate('[startup.adoption,startup.scheduled]');
            checkOrSeed(() => expect(scheduled, 'persisted adoption schedules transport once').toEqual([1, 2]),
              seed, 'persisted adoption schedules transport once');
            expect(received).toHaveLength(1);
          });
      }
    }, 25000);

    test(`${mode} leaves a baked surface when view preparation throws`, async () => {
      await journey(mode, {preAdopt:true, seed:'activationThrow'}, async ({page, received, click, wait}) => {
        const baked = await page.evaluate("document.querySelector('main').outerHTML");
        await page.evaluate('startup.resume()');
        await wait('activation error', 'startup.errors.length === 1');
        expect(await page.evaluate('startup.errors')).toEqual(['Uncaught Error: view preparation failed']);
        expect(await page.evaluate("document.querySelector('main').outerHTML")).toBe(baked);
        expect(received).toHaveLength(0);
        await click('away');
        await wait('native link still works', `location.pathname === '/other' && !!${read('other-pane')}`);
      });
    }, 25000);

    test(`${mode} retains a launch reply across held adoption`, async () => {
      for (const seed of [undefined, 'retireEarly']) {
        await journey(mode, {preAdopt:true, hold:true, path:'/arrivals/7', seed, variant:'pending'},
          async ({page, received, receipt, wait}) => {
            const launch = await receipt(0);
            launch.reply();
            if (!seed) await wait('early body read', 'startup.replies.length === 1');
            expect(await page.evaluate(`[${read('load-state')}.textContent, !!${read('row-0')}]`)).toEqual(['Pending 0', false]);
            const aborts = await page.evaluate('startup.aborts');
            checkOrSeed(() => expect(aborts, 'launch owner holds the reply through adoption').toEqual([]),
              seed, 'launch owner holds the reply through adoption');
            if (seed) return;
            await page.evaluate('startup.resume()');
            await wait('held transport task', 'startup.scheduled === 2');
            expect(await page.evaluate(`!!${read('row-0')}`)).toBe(false);
            await page.evaluate('startup.resume()');
            await wait('accepted launch reply', `!!${read('row-2')}`);
            expect(await page.evaluate('startup.decodes')).toBe(1);
            expect(received).toHaveLength(1);
          });
      }
    }, 25000);

    test(`${mode} queues first transport after a page task with live shell controls`, async () => {
      for (const [seed, size] of [[undefined, 3], [undefined, 24], ['inline', 3]]) {
        await journey(mode, {seed}, async ({page, receipt, wait, received}) => {
          const request = await receipt(0);
          await wait('page task', "startup.order.some(([kind])=>kind==='between')");
          const order = await page.evaluate('startup.order');
          expect(await page.evaluate('startup.cold')).toEqual(['0', false, false]);
          expect(await page.evaluate(`${read('marked')}.textContent`)).toBe('0');
          expect(order).toEqual([['between', false], ['transport', true]]);
          const boundaries = await page.evaluate('startup.boundaries');
          checkOrSeed(() => expect(boundaries, 'task order').toEqual([false, true]), seed, 'task order');
          request.reply(200, size);
          await wait('first reply', `!!${read('row-' + (size - 1))}`);
          expect(await page.evaluate('document.querySelectorAll(\'[data-testid^="row-"]\').length')).toBe(size);
          expect(await page.evaluate('startup.decodes')).toBe(1);
          expect(received).toHaveLength(1);
          if (!seed) console.log(`COLD_SHELL_LAW ${mode} entries=1 timers=2 starts=1 decodes=1 rows=${size} ms=${
            (await page.evaluate('performance.now()-startup.activationAt')).toFixed(1)}`);
        });
      }
    }, 25000);

    test(`${mode} answers a trusted press once while the transport task is held`, async () => {
      for (const seed of [undefined, 'tap']) {
        await journey(mode, {hold:true, seed, variant:'pending'}, async ({page, received, click, receipt, wait}) => {
          expect(await page.evaluate('startup.coldPending')).toBe('Pending 0');
          expect(await page.evaluate(`${read('load-state')}.textContent`)).toBe('Pending 0');
          await click('mark');
          expect(await page.evaluate('startup.clicks')).toEqual([['mark', true]]);
          const count = await page.evaluate(`${read('marked')}.textContent`);
          checkOrSeed(() => expect(count, 'trusted press committed once').toBe('1'), seed, 'trusted press committed once');
          if (!seed) {
            await click('refuse');
            expect(await page.evaluate(`${read('marked')}.textContent`)).toBe('1');
            expect(await page.evaluate(`${read('load-state')}.textContent`)).toBe('Pending 1');
            expect(await page.evaluate('startup.clicks')).toEqual([['mark', true], ['refuse', true]]);
          }
          expect(received).toHaveLength(0);
          await page.evaluate('startup.resume()');
          (await receipt(0)).reply();
          await wait('first reply', `!!${read('row-2')}`);
          expect(await page.evaluate(`${read('load-state')}.textContent`)).toBe(seed ? 'Settled 0' : 'Settled 1');
          expect(received).toHaveLength(1);
        });
      }
    }, 25000);

    test(`${mode} cancels the held transport while away and starts one after Back`, async () => {
      for (const seed of [undefined, 'cancelled']) {
        await journey(mode, {hold:true, seed}, async ({page, received, click, receipt, wait, settle}) => {
          await click('away');
          await wait('other pane', `location.pathname === '/other' && !!${read('other-pane')}`);
          expect(await page.evaluate('startup.clicks')).toEqual([['away', true]]);
          expect(await page.evaluate(`!!${read('collection')}`)).toBe(false);
          await page.evaluate('startup.resume()');
          if (seed) (await receipt(0)).reply();
          await settle();
          const away = await page.evaluate('startup.requests.length');
          checkOrSeed(() => expect(away, 'no transport while away').toBe(0), seed, 'no transport while away');
          await page.evaluate('history.back()');
          await wait('catalogue pane', `location.pathname === '/' && !!${read('collection')}`);
          (await receipt(away)).reply();
          await wait('back reply', `!!${read('row-2')}`);
          expect(received).toHaveLength(away + 1);
        });
      }
    }, 25000);

    test(`${mode} resumes original entries after a persisted Back`, async () => {
      await journey(mode, {hold:true, leave:true, variant:'pending'},
        async ({page, received, click, wait, receipt}) => {
          const identity = await page.evaluate('startup.identity');
          await click('mark');
          expect(await page.evaluate(`${read('load-state')}.textContent`)).toBe('Pending 1');
          await click('exit');
          await wait('outside document', 'document.title === "Outside page"');
          expect(received).toHaveLength(0);
          await page.evaluate('history.back()');
          await wait('returned shell', `!!${read('mark')}?.onclick && startup.shown.length > 0`);
          expect(await page.evaluate('startup.identity'), 'original document identity').toBe(identity);
          expect(await page.evaluate('startup.shown'), 'persisted pageshow').toEqual([false, true]);
          expect(await page.evaluate('startup.exited')).toBe(true);
          await wait('persisted page dispatches its held entry', 'startup.requests.length === 1');
          (await receipt(0)).reply();
          await wait('restored reply', `!!${read('row-2')}`);
          expect(await page.evaluate(`${read('load-state')}.textContent`)).toBe('Settled 1');
          expect(received).toHaveLength(1);
        });
    }, 25000);

    test(`${mode} a refused delivery closes an accepted startup gate`, async () => {
      for (const seed of [undefined, 'statusOnly']) {
        await journey(mode, {hold:true, variant:'gate', seed}, async ({page, received, click, receipt, wait, settle}) => {
          await click('mark');
          const blocker = await receipt(0);
          expect(blocker.path).toBe('/reply/arrival/blocker');
          blocker.reply();
          await wait('failed blocker after a refused view', `${read('gate-state')}?.textContent === 'Failed'`);
          await page.evaluate('startup.resume()');
          await settle();
          const requests = await page.evaluate('startup.requests.map(([path])=>path)');
          checkOrSeed(() => expect(requests, 'closed gate sends no inventory request').toEqual(['/arrival/blocker']),
            seed, 'closed gate sends no inventory request');
          if (seed) expect(requests).toEqual(['/arrival/blocker', '/inventory']);
          else expect(received.map(request => request.path)).toEqual(['/reply/arrival/blocker']);
        });
      }
    }, 25000);

    test(`${mode} a synchronous throw during deferred transport settles and retries once`, async () => {
      await journey(mode, {hold:true, variant:'pending', throwPath:'/inventory'},
        async ({page, received, click, receipt, wait, settle}) => {
          expect(await page.evaluate(`${read('load-state')}.textContent`)).toBe('Pending 0');
          await page.evaluate('startup.resume()');
          await settle();
          expect(await page.evaluate('startup.errors'), 'deferred exception has a delivery').toEqual([]);
          await wait('retry after synchronous throw', `!!${read('retry')}`);
          expect(await page.evaluate(`${read('load-state')}.textContent`)).toBe('Settled 0');
          expect(received).toHaveLength(0);
          await click('retry');
          (await receipt(0)).reply();
          await wait('settled retry', `!!${read('row-2')}`);
          expect(await page.evaluate('startup.requests.map(([path])=>path)')).toEqual(['/inventory', '/inventory']);
          expect(received).toHaveLength(1);
        });
    }, 25000);

    test(`${mode} a synchronous throw after activation refuses the press like the ordinary transport`, async () => {
      for (const [variant, hold] of [['gate-small', false], ['gate', true]]) {
        await journey(mode, {hold, variant, throwPath:'/arrival/blocker'},
          async ({page, received, click, receipt, settle}) => {
            if (hold) await page.evaluate('startup.resume()');
            const startup = await receipt(0);
            expect(startup.path).toBe('/reply/inventory');
            await click('mark');
            await settle();
            const attempts = await page.evaluate('startup.requests.length');
            expect(attempts).toBe(2);
            expect(received.map(request => request.path)).toEqual(['/reply/inventory']);
            await click('mark');
            await settle();
            expect(await page.evaluate(`${read('marked')}.textContent`), 'fresh press reads the restored value').toBe('1');
            expect(await page.evaluate('startup.errors')).toEqual([]);
            expect(await page.evaluate('startup.requests.length')).toBe(attempts + 1);
            expect((await receipt(1)).path).toBe('/reply/arrival/blocker');
          });
      }
    }, 25000);

    test(`${mode} starts in the activation turn in a hidden tab`, async () => {
      await journey(mode, {hold:true, background:true}, async ({page, receipt, wait}) => {
        await wait('page task', "startup.order.some(([kind])=>kind==='between')");
        expect(await page.evaluate('startup.activationState')).toEqual(['hidden', false]);
        expect(await page.evaluate('startup.order'), 'activation starts before the page task').toEqual([
          ['transport', true], ['between', true],
        ]);
        expect(await page.evaluate('startup.scheduled')).toBe(0);
        (await receipt(0)).reply();
      });
    }, 25000);

    test(`${mode} starts in the activation turn in a real prerender`, async () => {
      let html = readFileSync(join(output, mode, 'index.html'), 'utf8');
      html = once(html, '<script>(()=>{',
        `<script>(${observe})({hold:true})</script><script>(()=>{beforeActivation();`);
      html += '<script>fetch("/witness",{method:"POST",body:JSON.stringify(startup)})</script>';
      const attempts = [];
      let witness;
      const server = Bun.serve({hostname:'127.0.0.1', port:0, async fetch(request) {
        const path = new URL(request.url).pathname;
        if (path === '/witness') {
          witness = await request.json();
          return new Response();
        }
        if (path === '/reply/inventory') {
          attempts.push(path);
          return Response.json({rows:[{id:0, label:'Item 0'}]});
        }
        const body = path === '/trigger'
          ? '<script type="speculationrules">{"prerender":[{"source":"list","urls":["/"]}]}</script>'
          : html;
        return new Response(body, {headers:{'content-type':'text/html'}});
      }});
      // Attaching a page debugger causes Chromium to refuse prerendering.
      const {targetId} = await browser.cdp.send('Target.createTarget', {
        url:new URL('/trigger', server.url).href, browserContextId:browser.browserContextId,
      });
      try {
        await fixtureReady({evaluate:() => !!witness}, 'prerendered document witness', '');
        expect(witness.activationState).toEqual(['hidden', true]);
        expect(witness.requests, 'prerender sends during activation').toEqual([['/inventory', false]]);
        expect(witness.scheduled).toBe(0);
        expect(attempts).toEqual(['/reply/inventory']);
      } finally {
        await browser.cdp.send('Target.closeTarget', {targetId});
        server.stop(true);
      }
    }, 25000);

    test(`${mode} a hidden gap resumes when shown ahead of the held timer`, async () => {
      for (const options of [{preAdopt:true}, {hold:true}]) {
        await journey(mode, options, async ({page, receipt, received, wait, settle, call}) => {
        const cover = await browser.page();
        try {
          await browser.cdp.send('Page.bringToFront', {}, cover.sessionId);
          await wait('hidden document', "document.visibilityState === 'hidden'");
          await page.evaluate('startup.resume()');
          expect(received).toHaveLength(0);
          await call('Page.bringToFront');
          await wait('shown dispatch', 'startup.requests.length === 1');
          (await receipt(0)).reply();
          await wait('reply after visibility', `!!${read('row-2')}`);
          await page.evaluate('startup.resume()');
          await settle();
          expect(received).toHaveLength(1);
          expect(await page.evaluate('startup.scheduled')).toBe(2);
        } finally {
          await browser.cdp.send('Target.closeTarget', {targetId:cover.targetId});
        }
        });
      }
    }, 25000);

    test(`${mode} sends an ordinary held GET with its accepted referrer`, async () => {
      await journey(mode, {hold:true, variant:'referrer'}, async ({page, address, receipt, wait, settle}) => {
        await page.evaluate("history.pushState(history.state,'','/other')");
        expect(await page.evaluate('location.pathname')).toBe('/other');
        await page.evaluate('startup.resume()');
        await settle();
        expect(await page.evaluate('startup.requests'), 'ordinary request starts').toEqual([['/inventory', false]]);
        const request = await receipt(0);
        expect(request.referrer, 'HTTP Referer').toBe(address.href);
        request.reply();
        await wait('accepted reply', `${read('load-state')}.textContent === 'Settled 0'`);
      });
    }, 25000);

    for (const failure of ['http', 'network']) {
      test(`${mode} a ${failure} failure from the claimed launch GET waits and retries once`, async () => {
        await journey(mode, {hold:true, path:'/arrivals/7', variant:'pending', networkFailure:failure === 'network'},
          async ({page, received, click, receipt, wait, settle}) => {
            if (failure === 'http') (await receipt(0)).reply(503);
            await wait('launch failure buffered',
              failure === 'http' ? 'startup.replies.length === 1' : "startup.networkError === '/arrival/7'");
            expect(await page.evaluate(`${read('load-state')}.textContent`)).toBe('Pending 0');
            expect(await page.evaluate(`!!${read('retry')}`)).toBe(false);
            await page.evaluate('startup.resume()');
            await wait('launch retry available after resume', `!!${read('retry')}`);
            await click('retry');
            (await receipt(failure === 'http' ? 1 : 0)).reply();
            await wait('retried row', `!!${read('row-2')}`);
            await settle();
            expect(await page.evaluate('startup.requests')).toEqual([['/arrival/7', true], ['/arrival/7', false]]);
          });
      }, 25000);
    }

    test(`${mode} the replacement owns its reply when a claimed launch entry is superseded`, async () => {
      for (const seed of [undefined, 'wrongEntry']) {
        await journey(mode, {hold:true, path:'/arrivals/7', variant:'replace', seed},
          async ({page, received, click, wait, receipt, settle}) => {
            const original = await receipt(0);
            expect(original.path).toBe('/reply/arrival/7');
            original.reply(200, 24);
            await wait('launch body buffered', 'startup.replies.length === 1');
            await click('replace-request');
            expect(await page.evaluate('location.pathname')).toBe('/arrivals/8');
            const replacement = await receipt(1);
            expect(replacement.path).toBe('/reply/arrival/8');
            await page.evaluate('startup.resume()');
            await settle();
            const state = await page.evaluate(`[${read('load-state')}.textContent, !!${read('row-0')}]`);
            checkOrSeed(() => expect(state, 'buffered reply belongs to its entry').toEqual(['Pending 0', false]),
              seed, 'buffered reply belongs to its entry');
            if (seed) {
              expect(state).toEqual(['Settled 0', true]);
              return;
            }
            replacement.reply();
            await wait('replacement response', `!!${read('row-2')}`);
            expect(await page.evaluate(`!!${read('row-3')}`)).toBe(false);
            expect(received.map(request => request.path)).toEqual(['/reply/arrival/7', '/reply/arrival/8']);
          });
      }
    }, 25000);

    const replacements = [
      {kind:'arguments', variant:'arguments', path:'/reply/inventory/replacement', press:'mark'},
      {kind:'mutation refetch', variant:'mutation', path:'/reply/inventory', press:'save'},
      {kind:'Back then Forward', variant:'pending', path:'/reply/inventory', historyGap:true},
    ];
    for (const {kind, variant, path, press, historyGap} of replacements) {
      test(`${mode} the timer sends no superseded GET after ${kind}`, async () => {
        await journey(mode, {hold:true, variant, historyGap}, async ({page, received, click, wait, receipt, settle}) => {
          if (historyGap) {
            await page.evaluate('history.back()');
            await wait('Back to other', `location.pathname === '/other' && !!${read('other-pane')}`);
            await page.evaluate('history.forward()');
            await wait('Forward to catalogue', `location.pathname === '/' && !!${read('collection')}`);
          } else {
            await click(press);
          }
          let index = 0;
          if (kind === 'mutation refetch') {
            const mutation = await receipt(index++);
            expect(mutation.path).toBe('/reply/update');
            mutation.reply();
          }
          const replacement = await receipt(index);
          expect(replacement.path).toBe(path);
          expect(await page.evaluate(`${read('load-state')}.textContent.startsWith('Pending')`)).toBe(true);
          await page.evaluate('startup.resume()');
          replacement.reply();
          await wait('replacement settled', `!!${read('row-2')}`);
          await settle();
          expect(received.slice(index).map(request => request.path)).toEqual([path]);
        });
      }, 25000);
    }

    test(`${mode} the covered-pane journal drains a reentrant press before transport`, async () => {
      for (const seed of [undefined, 'lateJournal']) {
        await journey(mode, {variant:'pending', journal:true, seed}, async ({page, receipt, wait}) => {
          const request = await receipt(0);
          expect(await page.evaluate('startup.inside'), 'reentrant press waits for journal commit').toBe('0');
          const mark = await page.evaluate('startup.markAtDispatch');
          checkOrSeed(() => expect(mark, 'journal turn precedes transport').toBe('2'), seed, 'journal turn precedes transport');
          if (seed) expect(mark).toBe('1');
          request.reply();
          await wait('journal press settled', `${read('load-state')}.textContent === 'Settled 2'`);
        });
      }
    }, 25000);

    test(`${mode} schedules two tasks for eight accepted entries including keyed resources`, async () => {
      for (const seed of [undefined, 'perEntry']) {
        await journey(mode, {hold:!seed, variant:'keyed', seed}, async ({page, received, receipt, wait}) => {
          expect(await page.evaluate(`${read('authored-marker')}.textContent`)).toBe('/*resource.gates.end*/');
          const scheduled = await page.evaluate('startup.scheduled');
          checkOrSeed(() => expect(scheduled, 'two continuation tasks for eight entries').toBe(2),
            seed, 'two continuation tasks for eight entries');
          if (seed) expect(scheduled).toBe(9);
          else {
            expect(received).toHaveLength(0);
            await page.evaluate('startup.resume()');
          }
          for (let index = 0; index < 8; index++) (await receipt(index)).reply();
          await wait('eight deliveries', 'startup.decodes === 8');
          if (!seed) console.log(`COLD_SHELL_LAW ${mode} entries=8 timers=2 starts=8 decodes=8 ms=${
            (await page.evaluate('performance.now()-startup.activationAt')).toFixed(1)}`);
          await wait('catalogue rows', `!!${read('row-2')}`);
          expect(received.map(request => request.path).sort()).toEqual([
            '/reply/inventory',
            ...['five', 'four', 'one', 'seven', 'six', 'three', 'two'].map(key => '/reply/supplement/' + key),
          ]);
        });
      }
    }, 25000);

    test(`${mode} claims the request from the first script and applies an early reply once`, async () => {
      for (const seed of [undefined, 'unclaimed', 'swallowed', 'doubled']) {
        await journey(mode, {hold:true, path:'/arrivals/7', seed},
          async ({page, received, receipt, wait, settle}) => {
            const first = await receipt(0);
            expect(await page.evaluate('startup.requests')).toEqual([['/arrival/7', true]]);
            const aborts = await page.evaluate('startup.aborts');
            checkOrSeed(() => expect(aborts, 'first request was claimed').toEqual([]),
              seed === 'unclaimed', 'first request was claimed');
            if (!aborts.length) {
              first.reply();
              await wait('early body read', 'startup.replies.length === 1');
            }
            expect(await page.evaluate(`!!${read('row-0')}`)).toBe(false);
            await page.evaluate('startup.resume()');
            if (aborts.length) (await receipt(1)).reply();
            if (seed !== 'swallowed') await wait('claimed reply', `!!${read('row-2')}`);
            await settle();
            const rows = await page.evaluate('document.querySelectorAll(\'[data-testid^="row-"]\').length');
            checkOrSeed(() => expect(rows, 'buffered reply rendered once').toBe(3),
              seed === 'swallowed', 'buffered reply rendered once');
            if (seed !== 'swallowed') {
              const decodes = await page.evaluate('startup.decodes');
              checkOrSeed(() => expect(decodes, 'single reply preparation').toBe(1),
                seed === 'doubled', 'single reply preparation');
            }
            expect(await page.evaluate('startup.tasks')).toBe(1);
            expect(received).toHaveLength(aborts.length ? 2 : 1);
        });
      }
    }, 25000);

    test(`${mode} mounts retry on HTTP refusal and commits the retry once`, async () => {
      for (const seed of [undefined, 'http']) {
        await journey(mode, {seed}, async ({page, received, click, receipt, wait, settle}) => {
          (await receipt(0)).reply(503);
          await wait('HTTP refusal settled', `!!${read('retry')} || !!${read('row-0')}`);
          const refused = await page.evaluate(`[!!${read('retry')}, !!${read('row-0')}]`);
          checkOrSeed(() => expect(refused, 'HTTP refusal shows retry').toEqual([true, false]),
            seed, 'HTTP refusal shows retry');
          if (seed) return;
          await click('retry');
          expect(await page.evaluate('startup.clicks')).toEqual([['retry', true]]);
          (await receipt(1)).reply();
          await wait('retry result', `!!${read('row-2')}`);
          await settle();
          expect(await page.evaluate(`!!${read('retry')}`)).toBe(false);
          expect(received).toHaveLength(2);
        });
      }
    }, 25000);
  }
});
