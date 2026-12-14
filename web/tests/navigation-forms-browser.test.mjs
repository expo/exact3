import { afterAll, beforeAll, describe, test } from 'bun:test';
import assert from 'node:assert/strict';
import { cpSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { cdpBrowser } from '../../tools/browser/launch.mjs';
import { tool } from '../../tools/browser/paths.mjs';
import { documentFor } from './routes-publication.mjs';
import { routeScripts } from './support/route-scripts.mjs';

const root = resolve(import.meta.dir, '../..');
const app = join(root, 'apps/navigation-forms');
const exact = tool(root, 'exact', ['--locked', '-p', 'exact-cli', '--bin', 'exact']);
const inventory = Bun.TOML.parse(readFileSync(join(app, 'slice.toml'), 'utf8')).reply;
const replies = Object.fromEntries(inventory.map(row => [row.name, {
  ...row, content: readFileSync(join(app, row.body), 'utf8'),
}]));
const profiles = ['release', 'development'];
const selector = id => `[data-testid="${id}"]:not([inert] *)`;

function build(source, out, profile) {
  const result = Bun.spawnSync([exact, '--static-web', 'build', source, '--out', out,
    ...(profile === 'development' ? ['--dev'] : []), '--json'], { cwd: root });
  assert.equal(result.exitCode, 0, result.stdout.toString() + result.stderr.toString());
  const envelope = JSON.parse(result.stdout);
  const routes = join(out, 'routes.json');
  return { out, table: existsSync(routes) ? JSON.parse(readFileSync(routes, 'utf8')) : [],
    files: envelope.result.files };
}

function replaceOnce(text, from, to) {
  const parts = text.split(from);
  assert.equal(parts.length, 2, `seed needs exactly one anchor ${from}`);
  return parts.join(to);
}

function seedApp(dir, name, mutate) {
  const source = join(dir, name);
  cpSync(app, source, { recursive: true });
  const path = join(source, 'app.contract');
  writeFileSync(path, mutate(readFileSync(path, 'utf8')));
  return source;
}

function duplicateSave(source) {
  const withSlot = replaceOnce(source, '  mutation saved as shape Item refreshes list, item',
    '  mutation saved as shape Item refreshes list, item\n  mutation duplicate as shape Item');
  const send = '      send saved = updateItem(itemId, title, amount)';
  return replaceOnce(withSlot, send, `${send}\n      send duplicate = updateItem(itemId, title, amount)`);
}

function duplicateAfterReply(source) {
  const withSlot = replaceOnce(source, '  mutation saved as shape Item refreshes list, item',
    '  mutation saved as shape Item refreshes list, item then echoSave\n  mutation echo as shape Item');
  return replaceOnce(withSlot, '  action leave:\n',
    '  action echoSave:\n    send echo = updateItem(itemId, "Duplicate", 0)\n  action leave:\n');
}

function skipBackConfirmation(source) {
  return replaceOnce(source, 'button id="back" press=leave testId="back"', 'button id="back" press=discard testId="back"');
}

const regressions = {
  staleFields: [
    ['derive title = loaded ? (match draft { case some(d) => d.title, case none => originalTitle }) : ""',
      'derive title = match draft { case some(d) => d.title, case none => originalTitle }'],
  ],
  placeholder: [
    ['!pending(item) && !failed(item)', '!failed(item)'],
    ['case none => false })', 'case none => itemId == "0" })'],
  ],
  feedback: [['if saveOf == visit && failed(saved)', 'if failed(saved)']],
  enabledSave: [['disabled=(!canSave) testId="save"', 'testId="save"']],
  reselect: [['if nav.tab == tab && tab == "items"', 'if false']],
  backId: [['button id="back" press=leave', 'button press=leave']],
  unlinkedTab: [['role="tab" aria-controls="panel-items"', 'role="tab"']],
  collapsedPane: [['overflow-y="auto" testId=`\${entry.name}-pane`',
    'display=(entry.id == visit ? "flex" : "none") overflow-y="auto" testId=`\${entry.name}-pane`']],
  discardBoth: [['action discard:\n    drafts = drafts.filter(d => d.visit != visit)',
    'action discard:\n    drafts = []']],
};

const normalFlowProbe = `routes nav:
  tab items "/":
    editor "/edit"
component App:
  action open:
    if top(nav).name == "items":
      nav = push(nav, "/edit")
    else:
      nav = back(nav)
  view:
    main navigationKey=\`\${top(nav).id}\`:
      button press=open testId="item-1":
        text "Edit"
      for entry in stack(nav) key=entry.id:
        column navigationKey=\`\${entry.id}\` testId=\`\${entry.name}-pane\`:
          if entry.name == "items":
            text "Items" height=160
          if entry.name == "editor":
            h1 "Edit"
`;

const browserBackProbe = `routes nav:
  items "/":
    editor "/edit"
component App:
  state draft = ""
  action open:
    nav = push(nav, "/edit")
  action edit(value: string):
    draft = value
  action navigate(url: string):
    if draft == "":
      nav = go(nav, url)
    else:
      showModal("confirm")
  view:
    main navigationKey=\`\${top(nav).id}\` navigate=navigate:
      if top(nav).name == "items":
        button press=open testId="item-1":
          text "Edit"
      else:
        input input=edit value=draft aria-label="Title" testId="title"
      dialog id="confirm" aria-label="Discard changes?" testId="discard-dialog":
        text "Discard changes?"
`;

function serves(site, { patchReplies, size, heldRead, firstOnly, port }) {
  const scripts = routeScripts();
  const requests = [];
  const items = new Map([replies.item, replies.second].map(reply => [
    reply.path, JSON.parse(reply.content),
  ]));
  assert.deepEqual([...items.values()], JSON.parse(replies.list.content), 'list and detail fixtures agree');
  const completed = [];
  const active = new Set();
  const heldRequests = new Set();
  let sequence = 0;
  let unblock, released = false;
  const delayed = new Promise(resolve => { unblock = resolve; });
  const release = () => {
    released = true;
    unblock();
  };
  const json = (value, status = 200) => Response.json(value, { status, headers: { 'Cache-Control': 'no-store' } });
  const fallback = { [replies.saved.path]: replies.saved, [replies.secondSaved.path]: replies.secondSaved };
  async function fetch(request) {
    const path = new URL(request.url).pathname;
    if (path.startsWith('/regions/')) return scripts.region(site.out, path);
    if (path === '/favicon.ico') return new Response(null, { status: 204 });
    if (path.startsWith('/api/')) {
      const { method } = request;
      const reply = method === 'PATCH' ? patchReplies[sequence++] ?? fallback[path] : undefined;
      const held = method === 'GET' ? path === heldRead : reply?.held;
      const row = { method, path, body: null };
      active.add(row);
      requests.push(row);
      try {
        if (method === 'PATCH') {
          row.body = await request.json();
          if (!reply && path === '/api/items/0') return json({ error: 'Unknown item' }, 404);
          if (path !== reply?.path || method !== reply.method) return json({ error: 'Unexpected write' }, 400);
          if (held && !released) {
            heldRequests.add(row);
            await delayed;
          }
          if (reply.status !== 200) return json(JSON.parse(reply.content), reply.status);
          const { id, title, quantity } = row.body;
          if (`/api/items/${id}` !== path || typeof id !== 'string' || typeof title !== 'string' || typeof quantity !== 'number') {
            return json({ error: 'Invalid write body' }, 400);
          }
          const updated = { id: Number(id), title, quantity };
          items.set(path, updated);
          return json(updated);
        }
        if (method !== 'GET') return json({ error: 'Unexpected method' }, 405);
        if (path === replies.list.path) {
          const extra = Array.from({ length: size - items.size }, (_, i) => ({ id: i + 3, title: `Item ${i + 3}`, quantity: 1 }));
          return json([...items.values(), ...extra], replies.list.status);
        }
        const item = firstOnly && path === replies.second.path ? undefined : items.get(path);
        if (held && !released) {
          heldRequests.add(row);
          await delayed;
        }
        return item ? json(item) : json({ error: 'Unknown item' }, 404);
      } finally {
        completed.push(row);
        heldRequests.delete(row);
        active.delete(row);
      }
    }
    const route = documentFor(site.table, path);
    if (route.redirect) return Response.redirect(new URL(route.redirect, request.url), route.status);
    return new Response(Bun.file(join(site.out, route.document)), {
      status: route.status ?? 200,
      headers: { 'Content-Type': 'text/html; charset=utf-8', 'Cache-Control': 'no-store' },
    });
  }
  let server;
  try {
    server = Bun.serve({ hostname: '127.0.0.1', port, fetch });
  } catch (error) {
    if (!port || error.code !== 'EADDRINUSE') throw error;
    throw new Error('The Contract sources require loopback port 43189. Run the journey when that port is free.', { cause: error });
  }
  return {
    server, requests, completed, release,
    quiet: () => active.size === heldRequests.size,
    held: () => [...heldRequests].map(row => `${row.method} ${row.path}`),
    patches: () => requests.filter(row => row.method === 'PATCH' && row.body !== null),
  };
}

async function wait(label, read, expected = true) {
  const until = performance.now() + 3100;
  let actual;
  do {
    actual = await read();
    if (JSON.stringify(actual) === JSON.stringify(expected)) return actual;
    await Bun.sleep(12);
  } while (performance.now() < until);
  assert.deepEqual(actual, expected, label);
}

async function journey(site, run, { patchReplies = [], size = 2, heldRead, firstOnly = false, port = 43189 } = {}) {
  const api = serves(site, { patchReplies, size, heldRead, firstOnly, port });
  let browser, listener;
  try {
    browser = await cdpBrowser();
    const { sessionId } = await browser.page();
    const call = (method, params) => browser.cdp.send(method, params, sessionId);
    await call('Page.enable');
    await call('DOM.enable');
    const active = new Map();
    const aborted = new Set();
    listener = message => {
      if (message.sessionId !== sessionId) return;
      const { method, params } = message;
      if (method === 'Network.requestWillBeSent') {
        const path = new URL(params.request.url).pathname;
        if (path.startsWith('/api/')) active.set(params.requestId, `${params.request.method} ${path}`);
      }
      if (method === 'Network.loadingFailed' || method === 'Network.loadingFinished') {
        if (method === 'Network.loadingFailed' && params.canceled && active.get(params.requestId) === `GET ${heldRead}`) {
          aborted.add(params.requestId);
        }
        active.delete(params.requestId);
      }
    };
    browser.cdp.listeners.push(listener);
    await call('Network.enable');
    const evaluate = async expression => {
      const response = await call('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
      if (response.exceptionDetails) throw Error(response.exceptionDetails.exception?.description ?? response.exceptionDetails.text);
      return response.result.value;
    };
    const node = id => `document.querySelector(${JSON.stringify(selector(id))})`;
    const visible = id => evaluate(`!!${node(id)}?.getClientRects().length`);
    async function settled() {
      const frames = () => evaluate('new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))');
      let observed;
      await wait('browser and loopback settle after input', async () => {
        await frames();
        const count = api.requests.length;
        const held = api.held();
        const browserRequests = [...active.values()];
        const quiet = api.quiet() && browserRequests.every(request => {
          const index = held.indexOf(request);
          if (index < 0) return false;
          held.splice(index, 1);
          return true;
        });
        const stable = count === observed;
        observed = count;
        if (quiet && stable) return true;
        return { browserRequests, serverHeld: api.held(), serverIdle: api.quiet(), requests: count };
      });
    }
    const address = path => wait(`address ${path}`, () => evaluate('location.pathname'), path);
    const form = () => evaluate(`[${node('title')}?.value, ${node('quantity')}?.value, ${node('quantity')}?.inputMode]`);
    async function open(path, id) {
      const result = await call('Page.navigate', { url: new URL(path, api.server.url).href });
      assert.equal(result.errorText, undefined, path);
      await address(path);
      await wait(`visible ${id}`, () => visible(id));
    }
    async function click(id) {
      const point = await evaluate(`(() => { const n = ${node(id)}; n.scrollIntoView({ block: 'nearest' }); const r = n.getBoundingClientRect(); return {x:r.x+r.width/2, y:r.y+r.height/2}; })()`);
      for (const type of ['mousePressed', 'mouseReleased']) {
        await call('Input.dispatchMouseEvent', { type, ...point, button: 'left', clickCount: 1 });
      }
    }
    async function key(key, code, windowsVirtualKeyCode) {
      for (const type of ['keyDown', 'keyUp']) {
        const text = type === 'keyDown' && key === 'Enter' ? { text: '\r', unmodifiedText: '\r' } : {};
        await call('Input.dispatchKeyEvent', { type, key, code, windowsVirtualKeyCode, ...text });
      }
    }
    async function type(id, value) {
      await click(id);
      await evaluate(`${node(id)}.select()`);
      if (value) await call('Input.insertText', { text: value });
      else await key('Backspace', 'Backspace', 8);
    }
    async function traverse(by) {
      const { currentIndex, entries } = await call('Page.getNavigationHistory');
      const target = entries[currentIndex + by];
      assert.ok(target, `history can traverse ${by}`);
      await call('Page.navigateToHistoryEntry', { entryId: target.id });
    }
    async function ax(id, role, name, states = {}) {
      const { root: { nodeId } } = await call('DOM.getDocument');
      const node = await call('DOM.querySelector', { nodeId, selector: selector(id) });
      const { nodes: [found] } = await call('Accessibility.getPartialAXTree', { ...node, fetchRelatives: false });
      assert.equal(found.role.value, role, `${id} accessibility role`);
      assert.equal(found.name.value, name, `${id} accessible name`);
      const props = Object.fromEntries((found.properties ?? []).map(row => [row.name, row.value.value]));
      for (const [key, value] of Object.entries(states)) assert.equal(props[key], value, `${id} accessibility ${key}`);
    }
    async function countAX() {
      const { nodes } = await call('Accessibility.getFullAXTree');
      return nodes.filter(n => !n.ignored).length;
    }
    await run({ aborted, api, address, ax, call, click, countAX, evaluate, form, key, node, open, settled, traverse, type, visible });
  } finally {
    api.release();
    api.server.stop(true);
    if (listener) browser.cdp.listeners.splice(browser.cdp.listeners.indexOf(listener), 1);
    await browser?.close();
  }
}

async function editor(page) {
  await page.open('/', 'item-1');
  await page.click('item-1');
  await page.address('/items/1');
  await wait('live editor initial values', page.form, ['Pencils', '3', 'numeric']);
}

async function reform(page, title, quantity) {
  await page.type('title', title);
  await page.type('quantity', quantity);
  await wait('visible draft', page.form, [title, quantity, 'numeric']);
}

async function patchCount(page, count, label) {
  await page.settled();
  assert.equal(page.api.patches().length, count, label);
}

async function openSecond(page) {
  await page.click('item-2');
  await page.address('/items/2');
  await wait('the second item is editable', page.form, ['Folders', '5', 'numeric']);
}

async function confirmDiscard(page) {
  await wait('discard confirmation opens', () => page.visible('keep-editing'));
  await page.click('discard-edits');
}

async function submitOnce(page) {
  await editor(page);
  await reform(page, 'Pens', '4');
  await page.key('Enter', 'Enter', 13);
  await wait('Enter submits the form', () => page.api.patches().length > 0);
  await patchCount(page, 1, 'valid Save issues exactly one PATCH');
  assert.deepEqual(page.api.patches()[0], { method: 'PATCH', path: '/api/items/1', body: { id: '1', title: 'Pens', quantity: 4 } });
}

async function backConfirmation(page) {
  await editor(page);
  await page.type('title', 'Undone');
  await page.click('back');
  await wait('Back with an edit opens the discard confirmation', () => page.visible('keep-editing'));
  await page.address('/items/1');
  await page.click('discard-edits');
  await page.address('/');
  await page.click('item-1');
  await wait('confirmed departure discards the draft', page.form, ['Pencils', '3', 'numeric']);
}

async function heldSave(page, size, profile, visitSettings) {
  await page.open('/', 'item-1');
  assert.equal(await page.evaluate('document.querySelectorAll(\'[data-testid^="item-"]\').length'), size);
  const began = performance.now();
  await page.settled();
  assert.deepEqual(page.api.requests.map(row => row.path), [replies.list.path]);
  if (visitSettings) {
    await page.click('settings-tab');
    await page.address('/settings');
    await page.click('items-tab');
    await page.address('/');
    await page.settled();
    assert.equal(page.api.requests.length, 1, 'selecting Settings and returning adds no requests');
  }
  await page.click('item-1');
  await page.address('/items/1');
  await wait('loaded editor before delayed save', page.form, ['Pencils', '3', 'numeric']);
  await reform(page, 'Markers', '6');
  await page.settled();
  assert.deepEqual(page.api.requests.map(row => row.path), [replies.list.path, replies.item.path],
    'opening adds one GET and editing adds no requests');
  await page.click('save');
  await wait('held PATCH has been sent', () => page.api.patches().length > 0);
  const availability = page.ax('save', 'button', 'Save', { disabled: true }).then(() => null, error => error);
  await page.click('save');
  await page.click('quantity');
  await page.key('Enter', 'Enter', 13);
  await patchCount(page, 1, 'held save and two refused repeats issue exactly one PATCH');
  const disabledFailure = await availability;
  if (disabledFailure) throw disabledFailure;
  page.api.release();
  await wait('successful delayed reply refreshes list and item', () => page.api.requests.filter(r => r.method === 'GET').length, 4);
  await patchCount(page, 1, 'one accepted save has exactly one PATCH including its settlement');
  assert.deepEqual(page.api.patches()[0].body, { id: '1', title: 'Markers', quantity: 6 });
  assert.deepEqual(await page.form(), ['Markers', '6', 'numeric']);
  console.info(`${profile} network work: ${visitSettings ? 'after Settings' : 'Items only'}, ${size} list rows, ${page.api.requests.length} requests, ${(performance.now() - began).toFixed(1)} ms`);
}

async function awaiting(profile, run, failure) {
  try {
    await run();
  } catch (error) {
    if (!failure.test(error.message)) throw error;
    console.info(`${profile} awaited: ${error.message.split('\n')[0]}`);
  }
}

let dir, sites, seeds, probes;
beforeAll(() => {
  dir = mkdtempSync(join(tmpdir(), 'exact-navigation-forms-'));
  const sources = {
    duplicate: seedApp(dir, 'duplicate', duplicateSave),
    lateDuplicate: seedApp(dir, 'late-duplicate', duplicateAfterReply),
    back: seedApp(dir, 'back', skipBackConfirmation),
    ...Object.fromEntries(Object.entries(regressions).map(([name, edits]) => [
      name, seedApp(dir, name, source => edits.reduce((text, [from, to]) => replaceOnce(text, from, to), source)),
    ])),
  };
  const probeSources = {
    back: seedApp(dir, 'browser-back', () => browserBackProbe),
    flow: seedApp(dir, 'normal-flow', () => normalFlowProbe),
  };
  sites = Object.fromEntries(profiles.map(profile => [profile, build(app, join(dir, profile), profile)]));
  seeds = Object.fromEntries(profiles.map(profile => [profile, Object.fromEntries(Object.entries(sources)
    .map(([name, source]) => [name, build(source, join(dir, `${profile}-${name}`), profile)]))]));
  probes = Object.fromEntries(profiles.map(profile => [profile, Object.fromEntries(Object.entries(probeSources)
    .map(([name, source]) => [name, build(source, join(dir, `probe-${profile}-${name}`), profile)]))]));
  for (const profile of profiles) {
    const hello = build(join(root, 'apps/hello'), join(dir, `hello-${profile}`), profile);
    console.info(JSON.stringify({ profile, inventory: sites[profile].files, hello: hello.files }));
  }
}, 30000);
afterAll(() => { if (dir) rmSync(dir, { recursive: true, force: true }); });

for (const profile of profiles) describe(profile, () => {
  const run = async (body, { seed, witness, ...options } = {}) => {
    await journey(sites[profile], body, options);
    if (seed) {
      await assert.rejects(journey(seeds[profile][seed], body, options), error => {
        assert.match(error.message, witness);
        console.info(`${profile} seed ${seed} refused: ${error.message.split('\n')[0]}`);
        return true;
      });
    }
  };

  test('cold direct URL, live navigation, clean Back and Forward, and not-found agree', () => run(async page => {
    await page.open('/items/1', 'title');
    await wait('cold item has loaded', page.form, ['Pencils', '3', 'numeric']);
    const cold = await page.form();
    await page.ax('items-tab', 'tab', 'Items', { selected: true });
    await page.ax('title', 'textbox', 'Title');
    await page.ax('quantity', 'textbox', 'Quantity');
    await page.ax('save', 'button', 'Save');
    const editAX = await page.countAX();
    await page.open('/items/99', 'not-found');
    await page.ax('not-found', 'heading', 'Item not found');
    await editor(page);
    assert.deepEqual(await page.form(), cold);
    await page.traverse(-1);
    await page.address('/');
    await wait('Back settles on the keyed list', () => page.visible('item-1'));
    const listAX = await page.countAX();
    await page.traverse(1);
    await page.address('/items/1');
    await wait('Forward settles on the cold form', page.form, cold);
    console.info(`${profile} accessibility elements: Items ${listAX}, Editor ${editAX}`);
  }), 20000);

  test('tab switches retain the editor stack, draft, and pressed preference', () => run(async page => {
    await editor(page);
    await page.type('title', 'Not saved');
    await page.click('settings-tab');
    await page.address('/settings');
    await page.ax('settings-tab', 'tab', 'Settings', { selected: true });
    await page.ax('preference', 'button', 'Show item counts', { pressed: 'false' });
    await page.click('preference');
    await page.ax('preference', 'button', 'Show item counts', { pressed: 'true' });
    const settingsAX = await page.countAX();
    await page.click('items-tab');
    await page.address('/items/1');
    await wait('returning tab keeps its editor and draft', page.form, ['Not saved', '3', 'numeric']);
    await page.click('settings-tab');
    await page.address('/settings');
    await page.ax('preference', 'button', 'Show item counts', { pressed: 'true' });
    await page.click('items-tab');
    await page.address('/items/1');
    await wait('the second return restores the editor draft before Cancel', page.form, ['Not saved', '3', 'numeric']);
    await page.click('cancel');
    await wait('Cancel opens discard confirmation after returning', () => page.visible('keep-editing'));
    await page.click('discard-edits');
    await page.address('/');
    await page.ax('item-1', 'button', 'Pencils Quantity: 3');
    console.info(`${profile} accessibility elements: Settings ${settingsAX}`);
  }), 20000);

  test('validation blocks writes, survives a failed save, and permits one retry', () => run(async page => {
    await editor(page);
    await reform(page, '', 'no');
    await wait('empty required title feedback', () => page.visible('title-error'));
    await wait('invalid quantity feedback', () => page.visible('quantity-error'));
    await page.ax('title', 'textbox', 'Title', { invalid: 'true' });
    await page.ax('quantity', 'textbox', 'Quantity', { invalid: 'true' });
    await page.ax('save', 'button', 'Save', { disabled: true });
    await page.click('save');
    await patchCount(page, 0, 'two invalid fields issue zero PATCH requests');
    await page.type('quantity', '4');
    await page.click('save');
    await patchCount(page, 0, 'empty title alone issues zero PATCH requests');
    await reform(page, 'Pens', '4');
    await wait('title feedback clears', () => page.visible('title-error'), false);
    await wait('quantity feedback clears', () => page.visible('quantity-error'), false);
    await page.ax('title', 'textbox', 'Title', { invalid: 'false' });
    await page.ax('quantity', 'textbox', 'Quantity', { invalid: 'false' });
    await page.click('save');
    await wait('failed save feedback', () => page.visible('save-error'));
    await patchCount(page, 1, 'failed save issues one PATCH');
    assert.deepEqual(await page.form(), ['Pens', '4', 'numeric']);
    await page.ax('save', 'button', 'Save', { disabled: undefined });
    await page.click('save');
    await wait('retry clears failed save feedback', () => page.visible('save-error'), false);
    await wait('retry reaches server', () => page.api.patches().length, 2);
    await patchCount(page, 2, 'retry issues exactly one additional PATCH');
    assert.deepEqual(page.api.patches().map(r => r.body), Array(2).fill({ id: '1', title: 'Pens', quantity: 4 }));
    assert.deepEqual(await page.form(), ['Pens', '4', 'numeric']);
  }, { patchReplies: [replies.failed, replies.saved], seed: 'enabledSave', witness: /save accessibility disabled/ }), 20000);

  test('Return sends exactly one PATCH and a duplicate-write seed fails that check', async () => {
    await run(submitOnce);
    await assert.rejects(journey(seeds[profile].duplicate, submitOnce), error => {
      assert.match(error.message, /valid Save issues exactly one PATCH/);
      assert.equal(error.actual, 2);
      console.info(`${profile} duplicate-write seed refused: ${error.message} (2 requests)`);
      return true;
    });
  }, 20000);

  test('dismissing the named dialog preserves the draft and returns focus to its Cancel invoker', () => run(async page => {
    await editor(page);
    await page.type('title', 'Unsaved');
    await page.click('cancel');
    await wait('Cancel opens discard confirmation', () => page.visible('keep-editing'));
    await page.ax('discard-dialog', 'alertdialog', 'Discard changes?', { modal: true });
    await page.ax('keep-editing', 'button', 'Keep editing');
    await page.ax('discard-edits', 'button', 'Discard changes');
    console.info(`${profile} accessibility elements: Discard modal ${await page.countAX()}`);
    await page.click('keep-editing');
    await wait('dismissal closes the modal', () => page.visible('keep-editing'), false);
    assert.deepEqual(await page.form(), ['Unsaved', '3', 'numeric']);
    await wait('focus returns to the dialog invoker', () => page.evaluate('document.activeElement.dataset.testid'), 'cancel');
  }), 20000);

  test('authored Back confirms and discards; the skipped-confirmation seed fails that check', async () => {
    await run(backConfirmation);
    await assert.rejects(journey(seeds[profile].back, backConfirmation), error => {
      assert.match(error.message, /Back with an edit opens the discard confirmation/);
      console.info(`${profile} skipped-Back-confirmation seed refused: ${error.message}`);
      return true;
    });
  }, 20000);

  test('awaited: dirty browser Back asks before traversal because the receipt currently bypasses the leave decision', async () => {
    const check = async page => {
      const history = () => page.call('Page.getNavigationHistory');
      await page.type('title', 'Unsaved');
      const before = await history();
      await page.traverse(-1);
      await wait('dirty browser Back raises the discard confirmation', () => page.visible('discard-dialog'));
      await page.click('keep-editing');
      await wait('dismissing keeps the dirty entry and Forward history', history, before);
      assert.equal(await page.evaluate(`${page.node('title')}.value`), 'Unsaved');
    };
    await awaiting(profile, () => run(async page => {
      await editor(page);
      await page.click('settings-tab');
      await page.address('/settings');
      await page.traverse(-1);
      await page.address('/items/1');
      await wait('return from Settings settles', page.form, ['Pencils', '3', 'numeric']);
      const { currentIndex, entries } = await page.call('Page.getNavigationHistory');
      assert.ok(currentIndex < entries.length - 1, 'the editor has a real Forward entry');
      await check(page);
    }), /dirty browser Back raises the discard confirmation/);
    await awaiting(profile, () => journey(probes[profile].back, async page => {
      await page.open('/', 'item-1');
      await page.click('item-1');
      await page.address('/edit');
      await wait('probe shows its editor', () => page.visible('title'));
      await check(page);
    }, { port: 0 }), /dirty browser Back raises the discard confirmation/);
  }, 20000);

  test('a second visit waits blank for its own detail after the first item was displayed', () => run(async page => {
    await editor(page);
    await page.click('back');
    await page.address('/');
    await page.click('item-2');
    await page.address('/items/2');
    await wait('the second GET is held', () => page.api.requests.some(row => row.path === replies.second.path));
    assert.deepEqual(await page.form(), ['', '', 'numeric'], 'the pending editor never displays the previous item');
    await wait('the pending editor announces loading', () => page.visible('loading-item'));
    await page.ax('title', 'textbox', 'Title', { readonly: true });
    page.api.release();
    await wait('the current reply makes the form usable', page.form, ['Folders', '5', 'numeric']);
  }, {
    heldRead: replies.secondReadHeld.path,
    seed: 'staleFields', witness: /the pending editor never displays the previous item/,
  }), 20000);

  test('a cold zero ID is read-only until a real detail arrives', () => run(async page => {
    await page.open('/items/0', 'title');
    await wait('the zero-ID GET is held', () => page.api.requests.some(row => row.path === '/api/items/0'));
    await page.settled();
    const pending = await page.evaluate(`[
      ${page.node('title')}.readOnly, ${page.node('quantity')}.readOnly, ${page.node('save')}.disabled
    ]`);
    await page.type('title', 'No item');
    await page.click('save');
    page.api.release();
    await wait('zero ID settles on not found', () => page.visible('not-found'));
    await patchCount(page, 0, 'placeholder ID zero cannot issue a write');
    assert.deepEqual(pending, [true, true, true], 'zero ID keeps both fields read-only and Save disabled while it waits');
  }, { heldRead: '/api/items/0', seed: 'placeholder', witness: /placeholder ID zero cannot issue a write/ }), 20000);

  for (const held of [false, true]) test(`${held ? 'late' : 'settled'} failure stays with its submitting visit`, () => run(async page => {
    await editor(page);
    await reform(page, 'Rejected', '11');
    await page.click('save');
    await wait('the first visit submits', () => page.api.patches().length, 1);
    if (!held) await wait('the first visit shows its own failure', () => page.visible('save-error'));
    await page.settled();
    assert.deepEqual(await page.form(), ['Rejected', '11', 'numeric'], 'the submitted draft is still visible before leaving');
    await page.click('cancel');
    await confirmDiscard(page);
    await page.address('/');
    await openSecond(page);
    await page.ax('save', 'button', 'Save', { disabled: undefined });
    page.api.release();
    await patchCount(page, 1, 'departing does not repeat or write the next item');
    assert.equal(await page.visible('save-error'), false, 'the second visit never shows the first visit’s failure');
    assert.deepEqual(await page.form(), ['Folders', '5', 'numeric']);
  }, {
    patchReplies: [held ? replies.failedHeld : replies.failed],
    seed: 'feedback', witness: /the second visit never shows the first visit’s failure/,
  }), 20000);

  test('reselecting Items confirms a dirty draft before popping the stack', () => run(async page => {
    await editor(page);
    await reform(page, 'Unsaved', '9');
    await page.click('items-tab');
    await wait('reselecting Items opens the discard confirmation', () => page.visible('keep-editing'));
    await page.address('/items/1');
    await page.click('keep-editing');
    assert.deepEqual(await page.form(), ['Unsaved', '9', 'numeric']);
    await page.click('items-tab');
    await confirmDiscard(page);
    await page.address('/');
    await page.click('item-1');
    await wait('a fresh visit has no discarded draft', page.form, ['Pencils', '3', 'numeric']);
  }, { seed: 'reselect', witness: /reselecting Items opens the discard confirmation/ }), 20000);

  test('the route header binds Back by ID alongside its title', () => run(async page => {
    await editor(page);
    assert.deepEqual(await page.evaluate(`[
      ${page.node('back')}.id.split('@')[0], ${page.node('back')}.closest('header')?.querySelector('h2')?.textContent
    ]`), ['back', 'Edit item'], 'the native bar can resolve Back and the route title');
  }, { seed: 'backId', witness: /the native bar can resolve Back and the route title/ }), 20000);

  test('each tab exposes a linked stack panel', () => run(async page => {
    await page.open('/', 'item-1');
    // A split route can defer inactive stack rows, but both panel links must work
    // from either tab (LLP 1243.001 D4).
    for (const [active, path] of [['settings', '/settings'], ['items', '/']]) {
      await page.click(active + '-tab');
      await page.address(path);
      await wait(`${active} pane mounted`, () => page.visible(active + '-pane'));
      for (const tab of ['items', 'settings']) {
        const [listRole, role, id, mounted] = await page.evaluate(`(() => {
          const tab = ${page.node(tab + '-tab')};
          const panel = document.getElementById(tab.getAttribute('aria-controls'));
          return [tab.parentElement.getAttribute('role'), panel?.getAttribute('role'), panel?.id,
            !!panel?.querySelector('[data-testid="${tab}-pane"]')];
        })()`);
        assert.deepEqual([listRole, role, id], ['tablist', 'tabpanel', `panel-${tab}`], `${tab} exposes a linked stack panel`);
        if (tab === active) assert.ok(mounted, `${tab} contains its active pane`);
      }
    }
  }, { seed: 'unlinkedTab', witness: /items exposes a linked stack panel/ }), 20000);

  test('a covered list retains its box without moving the editor beneath it', () => run(async page => {
    await editor(page);
    const boxes = await page.evaluate(`[...document.querySelectorAll('[data-testid="item-1"]')].map(row => [
      row.getBoundingClientRect().height > 0, !!row.closest('[inert]'),
      ${page.node('back')}.getBoundingClientRect().top < innerHeight,
    ])`);
    assert.deepEqual(boxes, [[true, true, true]], 'covered pane geometry survives beside the placed editor');
  }, { size: 16, seed: 'collapsedPane', witness: /covered pane geometry survives beside the placed editor/ }), 20000);

  test('awaited: editor placement needs a host repair because a covered normal-flow pane keeps layout space', () =>
    awaiting(profile, () => journey(probes[profile].flow, async page => {
      await page.open('/', 'item-1');
      await page.click('item-1');
      await page.address('/edit');
      const [first, editor] = await page.evaluate(`[
        document.querySelector('[data-testid=items-pane]'),
        ${page.node('editor-pane')}
      ].map(node => [node.inert, node.getBoundingClientRect().top])`);
      assert.deepEqual([first[0], editor[0]], [true, false], 'only the first probe pane is covered');
      assert.equal(editor[1], first[1], 'a normal-flow editor starts at the outlet origin');
    }, { port: 0 }), /a normal-flow editor starts at the outlet origin/), 20000);

  async function secondRoundTrip(page) {
    await page.open('/', 'item-1');
    await page.click('settings-tab');
    await page.address('/settings');
    await page.click('preference');
    await page.click('items-tab');
    await page.address('/');
    await page.click('item-1');
    await page.address('/items/1');
    await wait('the first item GET is held', () => page.api.requests.some(row => row.path === replies.item.path));
    await page.click('back');
    await page.address('/');
    await openSecond(page);
    await reform(page, 'Archive folders', '27');
    const shown = () => page.evaluate(`[
      ${page.node('editor-pane')}.innerText,
      ${page.node('title')}.value, ${page.node('title')}.readOnly,
      ${page.node('quantity')}.value, ${page.node('quantity')}.readOnly, ${page.node('save')}.disabled
    ]`);
    const draft = await shown();
    page.api.release();
    await wait('the server releases the retired first reply', () => page.api.completed.some(row => row.path === replies.item.path));
    await page.settled();
    assert.deepEqual(await shown(), draft, 'releasing the first response leaves the second editor unchanged');
    await page.click('save');
    await wait('the second item PATCH reaches the server', () => page.api.patches().length, 1);
    await patchCount(page, 1, 'the two-record round trip writes once');
    assert.deepEqual(page.api.patches()[0], {
      method: 'PATCH', path: replies.secondSaved.path, body: { id: '2', title: 'Archive folders', quantity: 27 },
    });
    await page.click('back');
    await page.address('/');
    await page.ax('item-1', 'button', 'Pencils Quantity: 3');
    await page.ax('item-2', 'button', 'Archive folders Quantity: 27');
  }

  test('an outstanding first read leaves the second record’s typed round trip intact', async () => {
    const options = { heldRead: replies.firstReadHeld.path };
    await assert.rejects(run(secondRoundTrip, { ...options, firstOnly: true }), error => {
      assert.match(error.message, /the second item is editable/);
      console.info(`${profile} first-only server seed refused: ${error.message.split('\n')[0]}`);
      return true;
    });
    await run(secondRoundTrip, options);
  }, 20000);

  for (const switchTabs of [false, true]) test(`a first draft survives editing a second item ${switchTabs ? 'with a tab switch' : 'within Items'}`, () => run(async page => {
    await editor(page);
    await reform(page, 'First draft', '14');
    await wait('the editor can visit another item without leaving its draft', () => page.visible('other-item'));
    await page.click('other-item');
    await page.address('/items/2');
    await wait('the nested visit loads its own detail', page.form, ['Folders', '5', 'numeric']);
    await reform(page, 'Second draft', '17');
    if (switchTabs) {
      await page.click('settings-tab');
      await page.address('/settings');
      await page.click('items-tab');
      await page.address('/items/2');
      await wait('the second draft survives tab switching', page.form, ['Second draft', '17', 'numeric']);
      await page.click('items-tab');
      await wait('reselecting a two-editor stack asks before discarding both', () => page.visible('keep-stack'));
      await page.click('keep-stack');
      assert.deepEqual(await page.form(), ['Second draft', '17', 'numeric']);
    }
    await page.click('cancel');
    await confirmDiscard(page);
    await page.address('/items/1');
    await wait('discarding the second draft leaves the first draft intact', page.form, ['First draft', '14', 'numeric']);
    await page.click('other-item');
    await page.address('/items/2');
    await wait('revisiting the discarded item opens a clean visit', page.form, ['Folders', '5', 'numeric']);
    await page.click('cancel');
    await page.address('/items/1');
    await wait('a clean second departure also leaves the first draft intact', page.form, ['First draft', '14', 'numeric']);
    await page.click('cancel');
    await confirmDiscard(page);
    await page.address('/');
    await page.click('item-1');
    await wait('only the first discard decision clears its draft', page.form, ['Pencils', '3', 'numeric']);
    await patchCount(page, 0, 'draft and discard actions send no writes');
  }, { seed: 'discardBoth', witness: /discarding the second draft leaves the first draft intact/ }), 20000);

  test('the cold editor shows the same form before activation and while the item is pending', () => run(async page => {
    await page.call('Emulation.setScriptExecutionDisabled', { value: true });
    await page.open('/items/1', 'title');
    const cold = await page.form();
    await page.ax('title', 'textbox', 'Title', { readonly: true });
    await page.ax('quantity', 'textbox', 'Quantity', { readonly: true });
    await page.call('Emulation.setScriptExecutionDisabled', { value: false });
    await page.open('/items/1', 'title');
    await wait('activation starts a real item GET', () => page.api.requests.some(row => row.path === replies.item.path));
    await page.settled();
    assert.deepEqual(await page.form(), cold);
    await page.ax('title', 'textbox', 'Title', { readonly: true });
    await page.ax('quantity', 'textbox', 'Quantity', { readonly: true });
    page.api.release();
    await wait('cold form settles on the real reply', page.form, ['Pencils', '3', 'numeric']);
  }, { heldRead: replies.firstReadHeld.path }), 20000);

  test('Back aborts a real held item GET and a stale answer cannot reopen the editor', () => run(async page => {
    await page.open('/', 'item-1');
    await page.click('item-1');
    await page.address('/items/1');
    await wait('loopback receives the held item GET', () => page.api.requests.some(row => row.path === replies.item.path));
    await page.click('back');
    await page.address('/');
    await wait('Chrome cancels the retired item GET', () => page.aborted.size, 1);
    page.api.release();
    await wait('the list is still shown after the stale response', () => page.visible('item-1'));
    assert.equal(await page.visible('title'), false);
    await patchCount(page, 0, 'aborting an item read issues no write');
  }, { heldRead: replies.firstReadHeld.path }), 20000);

  for (const visitSettings of [false, true]) test(`one held save and its refused repeats have bounded network work ${visitSettings ? 'after Settings' : 'in Items'}`, async () => {
    for (const size of [2, 16]) {
      const steps = page => heldSave(page, size, profile, visitSettings);
      const options = { patchReplies: [replies.delayed, replies.delayed], size };
      await run(steps, options);
      await assert.rejects(journey(seeds[profile].duplicate, steps, options), error => {
        assert.match(error.message, /held save and two refused repeats issue exactly one PATCH/);
        assert.equal(error.actual, 2);
        return true;
      });
    }
    if (!visitSettings) {
      await assert.rejects(journey(seeds[profile].enabledSave, page => heldSave(page, 2, profile, visitSettings),
        { patchReplies: [replies.delayed] }), /save accessibility disabled/);
      await assert.rejects(journey(seeds[profile].lateDuplicate, page => heldSave(page, 2, profile, visitSettings),
        { patchReplies: [replies.delayed] }), error => {
        assert.match(error.message, /including its settlement/);
        assert.equal(error.actual, 2);
        console.info(`${profile} reply-triggered duplicate seed refused: 2 PATCH requests after settlement`);
        return true;
      });
    }
  }, 20000);
});
