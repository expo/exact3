import { expect, test } from 'bun:test';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { modules } from '../src/modules.js';
import { engine } from '../src/motion-runtime.js';

const root = resolve(import.meta.dir, '../..');
const hoverJs = readFileSync(resolve(root, 'web/src/hover.js'), 'utf8');
const modulesRs = readFileSync(resolve(root, 'web/src/modules.rs'), 'utf8');
const motionRs = readFileSync(resolve(root, 'web/src/motion.rs'), 'utf8');
const motionRuntimeJs = readFileSync(resolve(root, 'web/src/motion-runtime.js'), 'utf8');
const routesRs = readFileSync(resolve(root, 'web/src/routes.rs'), 'utf8');
const routeFocusJs = readFileSync(resolve(root, 'web/src/route-focus.js'), 'utf8');
const routeSessionJs = readFileSync(resolve(root, 'web/src/route-session.js'), 'utf8')
  .replace('/*route.ancestor*/', readFileSync(resolve(root, 'web/src/route-ancestor.js'), 'utf8'));
const routeUrlInputJs = readFileSync(resolve(root, 'web/src/route-url-input.js'), 'utf8');
const routeUrlEncodeJs = readFileSync(resolve(root, 'web/src/route-url-encode.js'), 'utf8');

function instantiateHover() {
  const frames = [];
  const r = {
    isConnected: true,
    contains: (node) => !node._detached,
  };
  const fn = new Function(
    'r',
    'addEventListener',
    'requestAnimationFrame',
    'cancelAnimationFrame',
    `${hoverJs}
     return { hover, queueHover, retireHover, releaseHover };`
  );
  const env = fn(
    r,
    () => {},
    (cb) => {
      frames.push(cb);
      return frames.length;
    },
    () => {}
  );
  return {
    ...env,
    r,
    flush() {
      while (frames.length) {
        const cb = frames.shift();
        cb();
      }
    },
  };
}

test('hover.js queueHover ignores touch pointerenter and unhovered touch pointerleave (REQ-L3-15.1)', () => {
  const { queueHover, flush } = instantiateHover();
  const node = { _retired: false };
  const delivered = [];
  const deliver = (ev) => {
    delivered.push([ev.type, ev.pointerType]);
    return 'Accepted';
  };

  // Touch tap sequence directly into queueHover must NOT emit hover true/false transitions.
  queueHover(node, deliver, { type: 'pointerenter', pointerType: 'touch' });
  flush();
  expect(delivered).toEqual([]);

  queueHover(node, deliver, { type: 'pointerleave', pointerType: 'touch' });
  flush();
  expect(delivered).toEqual([]);

  // Mouse enter works, and touch leave on an already-hovered mouse target still clears hover.
  queueHover(node, deliver, { type: 'pointerenter', pointerType: 'mouse' });
  flush();
  expect(delivered).toEqual([['pointerenter', 'mouse']]);

  queueHover(node, deliver, { type: 'pointerleave', pointerType: 'touch' });
  flush();
  expect(delivered).toEqual([
    ['pointerenter', 'mouse'],
    ['pointerleave', 'touch'],
  ]);
});

test('modules.js serializes concurrent calls in order and retries transient loader failures (REQ-L3-11.1 / REQ-L3-14.5)', async () => {
  // 1. Transient loader failure should retry cleanly before failing.
  let loadAttempts = 0;
  const order = [];
  let releaseFirst;
  const firstGate = new Promise((r) => {
    releaseFirst = r;
  });

  const host = modules(
    {},
    {
      ext: async () => {
        loadAttempts++;
        if (loadAttempts === 1) throw new TypeError('Failed to fetch dynamically imported module');
        return {
          implementation: () => ({
            slow: async (tag) => {
              order.push(`start:${tag}`);
              await firstGate;
              order.push(`end:${tag}`);
              return tag;
            },
            fast: async (tag) => {
              order.push(`start:${tag}`);
              order.push(`end:${tag}`);
              return tag;
            },
          }),
        };
      },
    },
    {},
    {},
    {}
  );

  // Calling concurrently should retry the transient first import failure and serialize calls.
  const p1 = host.call('ext', 'slow', ['a']);
  const p2 = host.call('ext', 'fast', ['b']);

  // Let microtasks flush so p1 starts while p2 must wait for p1 to settle.
  await new Promise((r) => setTimeout(r, 25));
  expect(loadAttempts).toBe(2);
  expect(order).toEqual(['start:a']);

  releaseFirst();
  const [r1, r2] = await Promise.all([p1, p2]);
  expect([r1, r2]).toEqual(['a', 'b']);
  expect(order).toEqual(['start:a', 'end:a', 'start:b', 'end:b']);
  host.destroy();
});

test('modules.js command does not leak unhandled rejection when loader rejects permanently (REQ-L3-14.1)', async () => {
  const errors = [];
  const host = modules(
    {},
    {
      broken: async () => {
        throw new Error('module load failed');
      },
    },
    {},
    {},
    {
      onError: (e) => errors.push(e.message),
    }
  );
  host.command('broken', 'share', [{ text: 'hi' }]);
  await new Promise((r) => setTimeout(r, 120));
  expect(errors.length).toBe(1);
  expect(errors[0]).toContain('module load failed');
  host.destroy();
});

test('modules.rs inline moduleCommand catches rejected $modReady without unhandled rejection (REQ-L3-14.1)', async () => {
  // Extract the moduleCommand function generated by web/src/modules.rs.
  const m = modulesRs.match(/function moduleCommand\([^)]*\)\{\{([\s\S]*?)\}\}\\/);
  expect(m).not.toBeNull();
  const body = m[1].replaceAll('{{', '{').replaceAll('}}', '}');
  let unhandled = null;
  const onUnhandled = (reason) => {
    unhandled = reason;
  };
  process.on('unhandledRejection', onUnhandled);
  try {
    const $modReady = Promise.reject(new Error('network reset loading exact-modules.mjs'));
    const moduleCommand = new Function('$modReady', `return function moduleCommand(ext,op,args){${body}}`)($modReady);
    moduleCommand('share', 'share', []);
    await new Promise((r) => setTimeout(r, 20));
    expect(unhandled).toBeNull();
  } finally {
    process.off('unhandledRejection', onUnhandled);
  }
});

test('motion-runtime.js engine() retries transient 5xx / network fetch failures on motion.wasm (REQ-L3-14.5)', async () => {
  const prevFetch = globalThis.fetch;
  const prevFiles = globalThis.__files;
  globalThis.__files = undefined;
  let attempts = 0;
  // Minimal valid empty WASM module (\0asm\1\0\0\0).
  const emptyWasm = new Uint8Array([0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00]);
  globalThis.fetch = async () => {
    attempts++;
    if (attempts === 1) return { ok: false, status: 503, arrayBuffer: async () => new ArrayBuffer(0) };
    if (attempts === 2) throw new TypeError('network reset');
    return { ok: true, status: 200, arrayBuffer: async () => emptyWasm.buffer };
  };
  try {
    const mo = await engine({ wasmUrl: 'http://localhost/motion.wasm' });
    expect(attempts).toBe(3);
    mo.close();
  } finally {
    globalThis.fetch = prevFetch;
    globalThis.__files = prevFiles;
  }
});

test('motion-runtime.js engine() refuses permanent HTTP 404 without passing HTML into WebAssembly.instantiate', async () => {
  const prevFetch = globalThis.fetch;
  const prevFiles = globalThis.__files;
  globalThis.__files = undefined;
  let attempts = 0;
  globalThis.fetch = async () => {
    attempts++;
    return { ok: false, status: 404, arrayBuffer: async () => new TextEncoder().encode('<html>404</html>').buffer };
  };
  try {
    let err = null;
    try {
      await engine({ wasmUrl: 'http://localhost/motion.wasm' });
    } catch (e) {
      err = e;
    }
    expect(err).not.toBeNull();
    expect(err.message).toContain('404');
    expect(attempts).toBe(1);
  } finally {
    globalThis.fetch = prevFetch;
    globalThis.__files = prevFiles;
  }
});

test('embedded routeArrive detects host top-layer dialog:modal blocking background app (REQ-L3-07.1)', () => {
  // Extract the embedded modal guard emitted by `web/src/routes.rs` into `/*arrival.overlay*/`.
  const m = routesRs.match(/const EMBED_MODAL: &str = "([^"]+)";/);
  expect(m).not.toBeNull();
  const embedModalGuard = m[1];
  const modalDialog = { open: true };
  const runCase = (insideModal) => {
    const frames = [];
    let focused = null;
    const heading = {
      tabIndex: 0,
      hasAttribute: () => false,
      focus(opts) {
        focused = ['heading', opts];
      },
    };
    const pane = {
      querySelector: () => heading,
      hasAttribute: () => false,
      focus(opts) {
        focused = ['pane', opts];
      },
    };
    const activeBody = {
      isConnected: true,
      matches: (sel) => sel.includes('body'),
    };
    const doc = {
      activeElement: activeBody,
      querySelector: (sel) => (sel === 'dialog:modal' ? modalDialog : null),
    };
    const r = {
      getRootNode: () => doc,
      querySelectorAll: () => [],
      closest: (sel) => (insideModal && sel === 'dialog:modal' ? modalDialog : null),
    };
    const src = routeFocusJs
      .replaceAll('/*native-pop{*/entry/*}else{*/const entry/*}native-pop*/', 'const entry')
      .replaceAll('/*native-pop{*/entry/*}else{*/entry/*}native-pop*/', 'entry')
      .replaceAll('/*embed{*/r.getRootNode()/*}else{*/document/*}embed*/', 'r.getRootNode()')
      .replace('/*arrival.cover*/', '')
      .replace('/*arrival.overlay*/', embedModalGuard)
      .replace('/*arrival.pane*/', 'targetPane');
    const routeArrive = new Function(
      'r',
      'document',
      'targetPane',
      'routeTop',
      'historyEntry',
      'routeVisible',
      'requestAnimationFrame',
      `${src}\nreturn routeArrive;`
    )(r, doc, pane, () => 1, () => 1, () => true, (cb) => frames.push(cb));
    routeArrive(1);
    while (frames.length) frames.shift()();
    return focused;
  };
  // Background embedded router blocked by host top-layer dialog:modal must NOT steal focus.
  expect(runCase(false)).toBeNull();
  // Embedded router INSIDE the open modal dialog still lands focus on its own heading.
  expect(runCase(true)).toEqual(['heading', { preventScroll: true }]);
});

test('route-session.js routeAncestor skips ancestor URL shadowed by an earlier literal sibling route (REQ-L3-06.2)', () => {
  // Routes: home "/", newItem "/item/new", item "/item/:item", edit "/item/:item/edit"
  const routeRows = [
    { name: 'home', parts: [], parent: null, notfound: false },
    { name: 'newItem', parts: ['item', 'new'], parent: 0, notfound: false },
    { name: 'item', parts: ['item', ':item'], parent: 0, notfound: false },
    { name: 'edit', parts: ['item', ':item', 'edit'], parent: 2, notfound: false },
  ];
  const paramNames = ['item'];
  // Extract routeMove + routeAncestor with ancestor=true, tabs=false, fallback=false, visit-params=true, path-params=true.
  const select = (src, choice, on) => {
    const start = `/*${choice}{*/`;
    const end = `/*}${choice}*/`;
    let out = '';
    let rest = src;
    while (rest.includes(start)) {
      const i = rest.indexOf(start);
      out += rest.slice(0, i);
      rest = rest.slice(i + start.length);
      const j = rest.indexOf('/*}else{*/');
      const yes = rest.slice(0, j);
      rest = rest.slice(j + '/*}else{*/'.length);
      const k = rest.indexOf(end);
      const no = rest.slice(0, k);
      rest = rest.slice(k + end.length);
      out += on ? yes : no;
    }
    return out + rest;
  };
  // First expand nested templates inside outer templates accurately by looping until fixed point.
  let s = routeSessionJs.split('/*development{*/')[0];
  const flags = {
    tabs: false,
    'split-push': false,
    'id-queries': false,
    continuation: false,
    'route-scroll': false,
    'saved-router': false,
    'visit-params': true,
    'path-params': true,
    redo: false,
    'other-tabs': false,
    'owner-kept': false,
    select: false,
    back: false,
    modal: false,
    guards: false,
    reset: false,
    'auth-fence': false,
    'empty-stack': true,
    'tab-contexts': false,
    fallback: false,
    ancestor: true,
    replace: false,
  };
  // Expand innermost markers first so nested `/*tabs{*/.../*fallback{*/.../*}fallback*//*}tabs*/` resolve cleanly.
  let prev;
  do {
    prev = s;
    s = s.replace(/\/\*([a-z-]+)\{\*\/((?:(?!\/\*(?:[a-z-]+\{|\}[a-z-]+)\*\/)[\s\S])*?)\/\*\}else\{\*\/((?:(?!\/\*(?:[a-z-]+\{|\}[a-z-]+)\*\/)[\s\S])*?)\/\*\}\1\*\//g, (_, k, yes, no) =>
      flags[k] ? yes : no
    );
  } while (s !== prev);
  s = s.replace('/*fallback.root*/', 'routeRows[0]');
  const routePathname = (row, params) =>
    '/' + row.parts.map((p) => (params && p.startsWith(':') ? encodeURIComponent(params[p.slice(1)]) : p)).join('/');
  const routeURL = (raw) => {
    const segs = raw === '/' ? [] : raw.slice(1).split('/').map(decodeURIComponent);
    const row = routeRows.find(
      (r) =>
        r.parts.length === segs.length &&
        r.parts.every((p, i) => (p.startsWith(':') ? !!segs[i] : p === segs[i]))
    );
    const params = Object.create(null);
    row.parts.forEach((p, i) => {
      if (p.startsWith(':')) params[p.slice(1)] = segs[i];
    });
    return { row, params, url: routePathname(row, params), fragment: '' };
  };
  const fn = new Function(
    'routeRows',
    'paramNames',
    'routePathname',
    'routeURL',
    'routeCapture',
    'nav',
    `${routeUrlInputJs}\n${routeUrlEncodeJs}\n${s}\nreturn { routeMove, routeAncestor };`
  );
  const { routeMove } = fn(routeRows, paramNames, routePathname, routeURL, () => {}, { stack: [], next: 0 });

  // Deep-linking `/item/new/edit`: its declared parent is `item` (`/item/:item`), whose substituted
  // URL `/item/new` actually matches the earlier literal route `newItem` instead of `item`!
  // The synthesized ancestor stack MUST NOT contain a bogus `item` entry with url `/item/new`.
  const opened = routeMove('open', { stack: [], next: 0 }, '/item/new/edit');
  const names = opened.stack.map((e) => [e[1], e[2]]);
  expect(names).toEqual([
    ['home', '/'],
    ['edit', '/item/new/edit'],
  ]);

  // Non-shadowed parameter `/item/42/edit` still synthesizes the full ancestor chain!
  const normal = routeMove('open', { stack: [], next: 0 }, '/item/42/edit');
  expect(normal.stack.map((e) => [e[1], e[2]])).toEqual([
    ['home', '/'],
    ['item', '/item/42'],
    ['edit', '/item/42/edit'],
  ]);
});

function localFixture(loader) {
  const host = modules({}, { 'local/meter': loader }, { 'meter-view': ['local/meter', 'meter'] });
  const node = { isConnected: true, closest: () => null, getClientRects: () => [1], children: [] };
  return { host, node };
}
const meterApi = {
  props: { meter: {} }, commands: { meter: { focus: {} } }, events: { meter: { frame: { kind: 'bytes' } } },
  ops: {}, values: {}, streams: { samples: [{kind: 'string'}, {kind: 'lossless', capacity: 1}] },
};

test('a queued command cannot follow a reused view across a prop revision', async () => {
  let calls = 0;
  const { host, node } = localFixture(() => ({
    __exact: meterApi, roster: { meter: { view: class { command() { calls++; } } } },
  }));
  await host.mountView(node, 'meter-view', {'@exact:id': 'first'});
  const pending = host.call('local/meter', 'focus', [{target:'first'}], undefined, {tag:'meter-view', command:'focus'});
  await host.mountView(node, 'meter-view', {'@exact:id': 'second'});
  await expect(pending).rejects.toThrow();
  expect(calls).toBe(0);
  host.destroy();
});

test('retiring a lease during delivery prevents a second pull and closes the iterator', async () => {
  let closed = false, pulls = 0;
  const { host } = localFixture(() => ({
    __exact: meterApi, async *samples() {
      try { pulls++; yield 'first'; pulls++; yield 'late'; }
      finally { closed = true; }
    },
  }));
  const c = new AbortController();
  await expect(host.call('local/meter','samples',[],c.signal,undefined,() => c.abort())).rejects.toThrow();
  expect(closed).toBe(true);
  expect(pulls).toBe(1);
  host.destroy();
});

test('a failed view can be remounted and bytes are snapshotted before emission', async () => {
  let attempts = 0;
  const { host, node } = localFixture(() => ({
    __exact: meterApi, roster: { meter: { view: class {
      constructor({events}) {
        if (++attempts === 1) throw Error('unavailable');
        const bytes = new Uint8Array([0,255]);
        events.emit('frame', bytes);
        bytes.fill(0);
        events.emit('frame', 'invalid');
      }
    } } },
  }));
  const received = [];
  const mount = () => host.mountView(node, 'meter-view', {}, (...event) => received.push(event));
  await mount().catch(() => {});
  await mount();
  expect(attempts).toBe(2);
  expect(received).toEqual([['exact:event:frame', ['AP8=']]]);
  host.destroy();
});

test('a session reserves its own presenter, rejects background calls and aborts its provider on close', async () => {
  const activation = {isActive: false};
  const root = {ownerDocument: {hidden:false, defaultView:{navigator:{userActivation:activation}}}};
  let started = 0;
  const loader = () => ({
    __exact: {...meterApi, ops: {open: [{}, {kind:'string'}, true]}},
    async open(_, {signal, document}) {
      expect(document).toBe(root.ownerDocument);
      started++;
      return new Promise(resolve => signal.addEventListener('abort', () => resolve('late'), {once:true}));
    },
  });
  const a = localFixture(loader).host, b = localFixture(loader).host;
  a(root);
  b(root);
  const start = h => h.call('local/meter', 'open');
  await expect(start(a)).rejects.toThrow('user activation');
  activation.isActive = true;
  const first = start(a), second = start(b);
  await Promise.all([a.ready(),b.ready()]);
  await expect(start(a)).rejects.toThrow('busy');
  expect(started).toBe(2);
  a.destroy();
  await expect(first).rejects.toThrow('module-cancelled');
  await expect(start(b)).rejects.toThrow('busy');
  b.destroy();
  await expect(second).rejects.toThrow('module-cancelled');
});

for (const kind of ['latest-value','lossless']) {
  test(kind+' closes an idle provider exactly once on retirement', async () => {
    let started, closes = 0;
    const opened = new Promise(resolve => { started = resolve; });
    const {host} = localFixture(() => ({
      __exact: {...meterApi, streams:{samples:[{kind:'string'}, {kind}]}},
      samples() {
        return {
          [Symbol.asyncIterator]() { return this; },
          next() { started(); return new Promise(() => {}); },
          return() { closes++; return Promise.resolve({done:true}); },
        };
      },
    }));
    host({ownerDocument:{defaultView:{}}});
    const abort = new AbortController();
    const call = host.call('local/meter','samples',[],abort.signal,undefined,()=>{throw Error('late')});
    await opened;
    abort.abort();
    await expect(call).rejects.toThrow('module-cancelled');
    host.destroy();
    await Bun.sleep(0);
    expect(closes).toBe(1);
  });
}

test('latest-value coalesces a burst and leaves no idle frame when the lease ends', async () => {
  let nextFrame, frames = 0, release;
  const queue = new Promise(resolve => { release = resolve; });
  const clock = {
    requestAnimationFrame(fn) { frames++; nextFrame = fn; return frames; },
    cancelAnimationFrame() { nextFrame = null; },
  };
  const {host} = localFixture(() => ({
    __exact: {...meterApi, streams:{samples:[{kind:'string'}, {kind:'latest-value',window_ms:16}]}},
    async *samples() {
      yield 'first';
      yield 'second';
      await queue;
      yield 'terminal';
    },
  }));
  host({ownerDocument:{defaultView:clock}});
  const samples = [];
  const call = host.call('local/meter','samples',[],undefined,undefined,x=>samples.push(x));
  await Bun.sleep(1);
  expect(samples).toEqual([]);
  expect(frames).toBe(1);
  nextFrame();
  await Bun.sleep(1);
  expect(samples).toEqual(['second']);
  expect(frames).toBe(1);
  release();
  expect(await call).toBe('terminal');
  expect(samples).toEqual(['second','terminal']);
  expect(nextFrame).toBeNull();
  host.destroy();
});

test('a recovered widget replaces the fallback and retirement invalidates its retry', async () => {
  let attempts=0;
  const {host,node} = localFixture(()=>({
    __exact:meterApi, roster:{meter:{view:class {
      constructor(){ if (++attempts % 2 === 1) throw Error('not ready'); }
    }}},
  }));
  node.ownerDocument = {createElement: () => ({
    remove() { node.children = node.children.filter(child=>child!==this); this.parentNode = null; },
  })};
  node.replaceChildren = retry => {retry.parentNode = node; node.children = [retry];};
  await host.mountView(node,'meter-view');
  expect(node.children).toHaveLength(1);
  await host.mountView(node,'meter-view');
  expect(node.children).toHaveLength(0);
  host.unmountView(node);
  await host.mountView(node,'meter-view');
  const retry = node.children[0];
  host.unmountView(node);
  retry.onclick?.();
  await host.ready();
  expect(attempts).toBe(3);
  expect(node.children).toHaveLength(0);
  host.destroy();
});
