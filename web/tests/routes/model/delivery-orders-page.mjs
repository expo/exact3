// A browser carrier whose arrivals and promise settlements can be delivered independently.
import assert from 'node:assert/strict';
import vm from 'node:vm';
import {Pane, recordReader, withoutStampGuard} from './emitted.mjs';
import {RouteNode, routeCSS, routeMedia} from '../../routes-hostless.mjs';
import {once} from '../../support/differential.mjs';
import {evidence} from './delivery-schedules.mjs';

const interceptable = Object.fromEntries(['push', 'replace'].map(kind => {
  const event = evidence.get('chromium/' + kind).find(([name, type]) => name === 'navigate' && type === kind);
  return [kind, event[6]];
}));

function overwriteRefusedEntry(source) {
  return once(source, 'result.committed.catch(release)',
    'result.committed.catch(()=>{release();stamp(routeTop()[2]);})');
}

const mutations = {
  'forget-arrival-entry': {route: source => once(source, /if\(from===(\$l\.)?entry\)(\$l\.)?entry=historyEntry\(\);/, '')},
  'stamp-only-receipt': {
    library: withoutStampGuard,
    route: source => once(source, 'if(url&&!active){', 'if(url&&!active){stamp(false);return;}if(url&&!active){'),
  },
  'drop-forward-after-back': {route: source => once(source, /routeRestore\(\);\s*\}\);/,
    'routeRestore();navigation.dropForward();});')},
  'push-from-wrong-entry': source => once(source, 'function stamp(url,push){',
    "function stamp(url,push){if(push&&url==='/x')navigation.stepBeforePush();"),
  'overwrite-refused-entry': overwriteRefusedEntry,
  'root-changes-on-back': source => once(source, 'function routeMove(op,live,raw,d,arrival){',
    '$&if(traversing){const slots=read();slots[0]=0;restore(slots);}'),
  'own-missing-on-forward': source => once(source, 'out.next=Math.max(out.next,id+1);keptLoad(id);', 'out.next=Math.max(out.next,id+1);'),
  'own-missing-beneath-top': {route: source => once(source, 'for(const [id] of keptVisits())keptLoad(id);',
    'keptLoad(routeTop()[0]);')},
  'ignore-toolbar-back': {route: source => once(source, "if(navigationType!=='traverse'){",
    "if(navigationType==='traverse'&&navigation.personBack)return;if(navigationType!=='traverse'){")},
  'push-at-toolbar-back': {route: source => once(source, /routeRestore\(\);\s*\}\);/,
    'routeRestore();if(navigation.personBack&&navigation.canSeedPush()){stamp(routeTop()[2],true);history.go(-1);}});')},
  'push-before-back-refusal': source => once(source, /const result=(?:\$c\.)?navigation\.traverseTo\(key\);/,
    '$&if(navigation.currentEntry.index+1<navigation.entries().length)stamp(routeTop()[2],true);'),
  'duplicate-accepted-push': source => once(source, 'function stamp(url,push){',
    "function stamp(url,push){originalStamp(url,push);if(push&&url==='/y')originalStamp(url,push);}function originalStamp(url,push){"),
  'release-after-deadline': source => once(source, 'result.committed.catch(release)',
    'result.committed.catch(()=>setTimeout(release,1000))'),
  'cancel-release': source => once(source, 'result.committed.catch(release)',
    'result.committed.catch(()=>{const timer=setTimeout(release,1000);clearTimeout(timer);})'),
  'handled-committed-rejection': source => once(source, 'result.committed.catch(release)',
    'result.committed.then(()=>{}).catch(release)'),
  'already-current-traversal': source => once(source, /const result=(?:\$c\.)?navigation\.traverseTo\(key\);/, `
    const sameKey=navigation.currentEntry.key,same=navigation.traverseTo(sameKey),signals=[];
    const note=phase=>entry=>{
      if(entry.key===sameKey)signals.push(phase);
      document.getElementById('marker').textContent=signals.join(',');
    };
    same.committed.then(note('committed'));
    same.finished.then(note('finished'));
    $&
  `),
  'require-traversal-announcement': {route: source => once(source,
    "navigation.addEventListener('currententrychange',({navigationType,from})=>{",
    `let announced;
    navigation.addEventListener('navigate',event=>{
      if(event.navigationType==='traverse')announced=event.destination.key;
    });
    navigation.addEventListener('currententrychange',({navigationType,from})=>{
      if(navigationType==='traverse'){
        if(!announced)return;
        announced=null;
      }
    `)},
};

class OrderedPane extends Pane {
  get isConnected() { return this.document.body.contains(this); }
  hasAttribute(name) { return this.getAttribute(name) !== null; }
  matches(selector) {
    assert.equal(selector, 'body,[inert],[inert] *');
    for (let pane = this; pane; pane = pane.parentElement)
      if (pane.inert || pane.hasAttribute('inert')) return true;
    return this.tagName === 'body';
  }
  querySelector(selector) {
    const key = /^\[data-k=(\w+)\]$/.exec(selector)?.[1];
    if (key) return this.querySelectorAll('[data-k]').find(node => node.dataset.k === key) ?? null;
    if (selector === ':scope>header :is(h1,h2,h3,h4,h5,h6,[role=heading])') {
      const heading = pane => pane.children.find(node => /^h[1-6]$/.test(node.tagName) ||
        node.getAttribute('role') === 'heading') ?? pane.children.map(heading).find(Boolean);
      return this.children.filter(node => node.tagName === 'header').map(heading).find(Boolean) ?? null;
    }
    return super.querySelector(selector);
  }
}

export function orderedPage(site, seed) {
  const b = { entries: [], at: -1, keys: 0 }, origin = 'https://routes.invalid';
  const current = () => b.entries[b.at];
  let listeners, windowListeners, root, queued, active;
  let blockReceipt, focusCount, timers, lastReceipt, personBack, toolbarTarget, traversalSignals;
  let entryWrites;
  let submissions, attempts, settlements, faults, frames, pushNumber, pushFault, pushAction, carrier, unstamped, entryListeners;
  const click = id => {
    if (id.startsWith('own-edit')) id += '-' + root.querySelector('[data-testid=visit]').textContent;
    const node = root.querySelectorAll('[data-testid='+id+']').find(node => !node.closest('[inert]'));
    assert.ok(node, 'authored button ' + id);
    return node.click();
  };
  const location = {
    origin,
    get hash() { return new URL(current().url, origin).hash; },
    get pathname() { return new URL(current().url, origin).pathname; },
    get search() { return new URL(current().url, origin).search; },
  };
  let readState;
  const view = e => e.view ??= ({
    get index() { return b.entries.indexOf(e); },
    key: e.key, id: e.id, url: origin + e.url, getState: () => readState(e.record),
    addEventListener(kind, listener) {
      if (kind === 'dispose') {
        if (!entryListeners.has(e)) entryListeners.set(e, []);
        entryListeners.get(e).push(listener);
      }
    },
  });
  function disposed(entries) {
    for (const entry of entries) {
      for (const listener of entryListeners.get(entry) ?? []) listener({target:view(entry)});
      entryListeners.delete(entry);
    }
  }
  const fire = (name, event) => {
    let stopped = false;
    const delivered = {defaultPrevented:false, ...event, stopImmediatePropagation() { stopped = true; }};
    for (const f of listeners[name] ?? []) {
      f(delivered);
      if (stopped) break;
    }
    return delivered;
  };
  const local = (url) => { const u = new URL(url, origin + current().url); return u.pathname + u.search + u.hash; };
  let refuseNext, time = 0, nextTimer = 0;
  let seededPush = false;
  function settle(request, phase, status, value) {
    if (request.signals.has(phase)) return false;
    request.signals.add(phase);
    settlements.push([request.id, phase, status, status === 'fulfilled' ? value.key : value.name]);
    if (status === 'fulfilled') request[phase].resolve(value);
    else request[phase].reject(value);
    return true;
  }
  const navigation = {
    get currentEntry() { return view(current()); },
    get transition() { return active?.transition ?? null; },
    get personBack() { return personBack; },
    dropForward() { disposed(b.entries.splice(b.at + 1)); },
    stepBeforePush() { b.at--; },
    canSeedPush() {
      if (seededPush) return false;
      seededPush = true;
      return true;
    },
    entries: () => b.entries.map(view),
    updateCurrentEntry({ state }) {
      if (unstamped !== current().key) current().record = structuredClone(state);
      entryWrites.push(current().key);
      fire('currententrychange', { from: view(current()) });
    },
    addEventListener(name, f) { (listeners[name] ??= []).push(f); },
    traverseTo(key, options) {
      const refusal = refuseNext;
      refuseNext = null;
      attempts.push({
        key, refusal: refusal ?? null, url:b.entries.find(e => e.key === key)?.url,
        from:b.entries.slice(b.at).map(e => ({key:e.key, url:e.url, top:e.record?.router?.stack.at(-1)?.slice(0, 3)})),
      });
      if (refusal === 'missing') return {};
      if (refusal === 'throw') throw new DOMException('traversal refused', 'InvalidStateError');
      const committed = Promise.withResolvers(), finished = Promise.withResolvers();
      committed.promise.catch(() => {});
      finished.promise.catch(() => {});
      const request = { key, options, committed, finished, signals:new Set(), holding:true,
        transition:{finished:finished.promise}, id:submissions.length };
      submissions.push(request);
      if (key === current().key) {
        request.holding = false;
        settle(request, 'committed', 'fulfilled', view(current()));
        settle(request, 'finished', 'fulfilled', view(current()));
      } else {
        active = request;
        queued.push(request);
      }
      return {committed:committed.promise, finished:finished.promise};
    },
  };
  const departure = (navigationType, url) => ({ navigationType, canIntercept: false, hashChange: false, downloadRequest: null, sourceElement: null, destination: { url: origin + url }, preventDefault() {}, intercept() {} });
  function historyDeparture(kind, url) {
    let handler;
    fire('navigate', {...departure(kind, url), canIntercept:interceptable[kind],
      intercept(options) { handler = options.handler; }});
    return handler;
  }
  const history = {
    get state() { return current().state ?? null; },
    pushState(state, _, raw) {
      const url = local(raw);
      if (++pushNumber === pushFault) {
        faults.push('push ' + pushNumber + ' refused at ' + url);
        throw new DOMException('scheduled history push ' + pushNumber, 'SecurityError');
      }
      const handler = historyDeparture('push', url);
      const forward = b.entries.slice(b.at + 1);
      b.entries.length = ++b.at;
      b.entries.push({ key: 'k' + b.keys++, id: b.keys, url, state });
      if (seed === 'missing-entry-record') unstamped = current().key;
      fire('currententrychange', { navigationType: 'push' });
      disposed(forward);
      if (carrier === 'firefox') for (const request of queued) request.stalled = true;
      const nested = pushAction;
      pushAction = null;
      if (nested) click(nested);
      handler?.();
    },
    replaceState(state, _, raw) {
      const url = local(raw);
      const handler = historyDeparture('replace', url);
      const previous = current();
      b.entries[b.at] = {key:previous.key, url, state, id:'r' + b.keys++};
      fire('currententrychange', {navigationType:'replace', from:view(previous)});
      disposed([previous]);
      handler?.();
    },
    go(delta) {
      traverse(b.at + delta);
    },
  };
  function arrival(index, person) {
    if (!b.entries[index]) return;
    if (index === b.at) return;
    const from = view(current());
    if (person) for (const request of queued) request.holding = false;
    b.at = index;
    traversalSignals.push(['entry', current().url]);
    lastReceipt = { navigationType: 'traverse', from };
    try {
      if (blockReceipt === 'cache') for (const f of windowListeners.pageshow ?? []) f({persisted:true});
      if (blockReceipt !== 'cache') fire('currententrychange', lastReceipt);
    }
    finally { blockReceipt = false; }
  }
  function announce(index, request, userInitiated = !request) {
    if (!b.entries[index] || index === b.at) return;
    const destination = b.entries[index];
    traversalSignals.push(['navigate', request ? 'authored' : 'person', destination.url]);
    fire('navigate', { ...departure('traverse', destination.url), destination: view(destination),
      userInitiated, info: request?.options?.info });
  }
  function traverse(index, request) {
    if (!request?.announced) announce(index, request);
    arrival(index, !request);
  }
  async function tick(until = time) {
    await Promise.resolve();
    for (;;) {
      let next;
      for (const timer of timers.values()) {
        if (timer.deadline <= until && (!next || timer.deadline < next.deadline)) next = timer;
      }
      if (!next) break;
      time = next.deadline;
      timers.delete(next.id);
      next.run();
      await Promise.resolve();
    }
    time = until;
    await Promise.resolve();
  }
  function boot() {
    listeners = { navigate: [], currententrychange: [event => {
      if (blockReceipt && event.navigationType === 'traverse') event.stopImmediatePropagation();
    }] };
    windowListeners = {};
    queued = []; timers = new Map(); active = lastReceipt = null; blockReceipt = false; focusCount = [];
    toolbarTarget = null; traversalSignals = [];
    entryWrites = [];
    submissions = []; attempts = []; settlements = []; faults = []; frames = []; pushNumber = 0; entryListeners = new Map();
    pushFault = pushAction = carrier = unstamped = null;
    const document = { head: { insertAdjacentHTML() {} }, createElement(tag) {
      const pane = new OrderedPane(tag, this), focus = pane.focus;
      pane.focus = (...args) => { focusCount.push(location.pathname); focus.apply(pane, args); };
      return pane;
    }, activeElement: null };
    root = document.body = new OrderedPane('body', document);
    document.querySelector = () => null;
    document.getElementById = id => root.querySelector('[data-testid='+id+']');
    document.currentScript = { parentNode: root, parentElement: root, replaceWith() {}, remove() {} };
    const context = vm.createContext({
      document, location, history, navigation, console, crypto, URL, AbortController, DOMException, structuredClone,
      Element: RouteNode, CSS: routeCSS, matchMedia: routeMedia,
      performance: {now: () => time},
      setTimeout(run, delay = 0, ...args) {
        const id = ++nextTimer, deadline = time + Math.max(0, Number(delay) || 0);
        if (seed !== 'skip-redirect-timer') timers.set(id, {id, deadline, run:() => run(...args)});
        return id;
      },
      clearTimeout: id => timers.delete(id),
      requestAnimationFrame: f => frames.push(f), scrollTo() {}, getComputedStyle: () => ({ visibility: 'visible' }), scrollX: 0, scrollY: 0,
      MutationObserver: class { observe() {} disconnect() {} },
      addEventListener(name, f) { (windowListeners[name] ??= []).push(f); },
      fetch: () => new Promise(() => {}),
    });
    context.self = context;
    readState = recordReader.runInContext(context);
    return site.script(location.pathname, mutations[seed]).runInContext(context);
  }
  const leave = (kind, url) => { fire('navigate', departure(kind, url)); for (const f of windowListeners.pagehide ?? []) f({ persisted: false }); };
  const router = (nav) => nav && { tab: nav.tab ?? nav.stack[0][3], tabs: (nav.tabs ?? [[nav.stack[0][3], nav.stack]]).map(([name, stack]) => [name, stack.map((v) => [v[0], v[2]])]), next: nav.next };
  const displayedRouter = () => {
    const tabNode = root.querySelector('[data-testid=router-tab]');
    assert.ok(tabNode, 'authored DOM has no router tab at ' + current().url + ': ' + root.textContent);
    const tab = tabNode.textContent;
    const tabs = new Map();
    for (const node of root.querySelectorAll('[data-testid=router-visit]')) {
      const [name, id, url] = node.textContent.split('|');
      if (!tabs.has(name)) tabs.set(name, []);
      tabs.get(name).push([Number(id), url]);
    }
    assert.ok(tabs.has(tab), 'authored DOM publishes the selected stack');
    return {tab, tabs:[...tabs]};
  };
  const cache = () => { for (const f of windowListeners.pageshow ?? []) f({persisted:true}); };
  function orderLink(url) {
    const sameAddress = url.split('#')[0] === current().url.split('#')[0];
    let handler, prevented = false;
    const result = fire('navigate', {...departure('push', url), canIntercept:true,
      hashChange:sameAddress && url !== current().url,
      preventDefault() { prevented = true; }, intercept(options) { handler = options.handler; }});
    if (prevented || result.defaultPrevented) return;
    const from = view(current());
    const saved = sameAddress ? current().record : undefined;
    const forward = b.entries.slice(b.at + 1);
    if (carrier === 'firefox') for (const request of queued) request.stalled = true;
    b.entries.length = ++b.at;
    b.entries.push({key:'k'+b.keys++, id:b.keys, url, record:saved});
    fire('currententrychange', {navigationType:'push', from});
    disposed(forward);
    handler?.();
  }
  async function order([kind, arg, mode]) {
    if (kind === 'carrier') carrier = arg;
    else if (kind === 'cache-notice') cache();
    else if (kind === 'push-fault') { pushNumber = 0; pushFault = arg; }
    else if (kind === 'nested-push') pushAction = arg;
    else if (kind === 'focus-control') root.querySelector('[data-testid='+arg+']').focus();
    else if (kind === 'frames') for (const frame of frames.splice(0)) frame();
    else if (kind === 'link') orderLink(arg);
    else if (kind === 'external-push') history.pushState(null, '', arg);
    else if (kind === 'announce-traversal') {
      const request = submissions[arg], index = b.entries.findIndex(entry => entry.key === request?.key);
      if (index < 0 || index === b.at) return 'no traversal destination';
      announce(index, request);
      request.announced = true;
    } else if (kind === 'announce-toolbar') {
      const index = b.at + arg;
      if (!b.entries[index] || index === b.at) return 'no toolbar destination';
      toolbarTarget = b.entries[index];
      announce(index, undefined, false);
    } else if (kind === 'toolbar') {
      const index = mode === 'entry-only' ? b.entries.indexOf(toolbarTarget) : b.at + arg;
      if (!b.entries[index] || index === b.at) return 'no toolbar destination';
      personBack = arg < 0;
      try {
        if (mode === 'entry-only') {
          toolbarTarget = null;
          arrival(index, true);
        } else traverse(index);
      } finally { personBack = false; }
    } else if (kind === 'reject-phase' || kind === 'arrival' || kind === 'promise') {
      const request = submissions[arg];
      if (!request) return 'no submission';
      const index = b.entries.findIndex(e => e.key === request.key);
      if (kind === 'reject-phase') {
        const [phase, name] = mode;
        request.holding = false;
        if (request === active) active = null;
        if (!settle(request, phase, 'rejected', new DOMException('scheduled ' + phase + ' rejection', name)))
          return 'no new promise signal';
      } else {
        if (request.stalled) return 'carrier withheld arrival';
        if (index < 0) return 'disposed destination';
        if (kind === 'arrival') {
          request.holding = false;
          queued = queued.filter(item => item !== request);
          if (request === active) active = null;
          if (index === b.at) {
            const committed = settle(request, 'committed', 'fulfilled', view(current()));
            const finished = settle(request, 'finished', 'fulfilled', view(current()));
            await tick();
            return committed || finished ? 'settled current entry' : 'no new promise signal';
          }
          if (mode === 'cache-first') blockReceipt = 'cache';
          if (mode === 'promise-first') blockReceipt = 'receipt';
          try { traverse(index, request); } finally { blockReceipt = false; }
          if (mode === 'promise-first') settle(request, 'committed', 'fulfilled', view(b.entries[index]));
        } else if (!settle(request, mode, 'fulfilled', view(b.entries[index]))) return 'no new promise signal';
      }
    } else return;
    await tick();
    return 'delivered';
  }
  return {
    async cold() {
      b.entries.push({key:'k'+b.keys++, id:b.keys, url:'/'});
      b.at = 0;
      await boot();
      await tick();
    },
    async order(event) {
      const [kind, arg] = event;
      try {
        const result = await order(event);
        if (result !== undefined) return result;
        if (kind === 'action') click(arg);
        else if (kind === 'reload') {
          leave('reload', current().url);
          await boot();
        } else if (kind === 'advance') {
          assert.ok(Number.isFinite(arg) && arg >= 0, 'clock advance must be nonnegative');
          await tick(time + arg);
          return 'delivered';
        } else if (kind === 'silent') { queued = []; active = null; }
        else if (kind === 'refuse-traversal') refuseNext = arg;
        else if (kind === 'repeat') {
          if (lastReceipt) fire('currententrychange', lastReceipt);
        } else throw Error('unhandled delivery event ' + JSON.stringify(event));
        await tick();
        return 'delivered';
      } catch (error) {
        if (error.name !== 'SecurityError' || !error.message.startsWith('scheduled history push ')) throw error;
        return 'history write threw';
      }
    },
    details() {
      const refusal = root.routeCheck?.entry?.refusal;
      return {
        at: b.at, entryWrites: entryWrites.slice(),
        refusal, router:refusal ? null : displayedRouter(),
        owed: queued.map(({key}) => key),
        entries: b.entries.map(({key, url, record}) =>
          ({key, url, router: router(record?.router), top: record?.router?.stack.at(-1)?.slice(0, 3), kept: record?.kept})),
        top:refusal ? null : root.querySelector('[data-testid=top]').textContent,
        visit:refusal ? null : Number(root.querySelector('[data-testid=visit]').textContent),
        value: Number(root.querySelector('[data-testid=count]')?.textContent),
        own: Object.fromEntries(root.querySelectorAll('[data-testid=own-value]')
          .map(node => node.textContent.split('|').map(Number))),
        navigations: root.querySelector('[data-testid=navigations]')?.textContent,
        attempts:attempts.slice(), settlements:settlements.slice(), faults:faults.slice(), restored:focusCount.length,
        toolbarTarget:toolbarTarget && {key:toolbarTarget.key, url:toolbarTarget.url},
        traversalSignals:traversalSignals.slice(),
        holding:queued.filter(request => request.holding && !request.stalled).map(request => request.id),
        focus:root.document.activeElement?.dataset.testid,
        marker:refusal ? null : root.querySelector('[data-testid=marker]').textContent,
      };
    },
  };
}
