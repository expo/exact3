import assert from 'node:assert/strict';
import { cpSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { chromium } from 'playwright-core';
import { chromium as configuredBrowser } from '../../../tools/browser/launch.mjs';
import { test } from 'bun:test';
import { browserEnv, command, connect, passed, root } from './web-browser.mjs';
import { inStarter, measuredSelection, profiles, workload } from './web-reading.mjs';

const target = workload.step.find(row => row.id === 'select-starter').node;
const read = (app, env, ...args) => command(app, env, ...args).then(passed);
const show = async (app, env) => (await read(app, env, 'show', 'web')).selection;
const select = async (app, env, ...args) => (await read(app, env, 'select', 'web', ...args)).selection;
const source = app => readFileSync(join(app, 'app.contract'), 'utf8');

function browserTest(name, body, prepare) {
  test(name, async () => {
    const dir = mkdtempSync(join(tmpdir(), 'selection-'));
    try {
      const env = browserEnv(dir);
      await inStarter(dir, env, profiles.unthrottled, (app, browser) => body(app, env, browser), prepare);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  }, 30_000);
}

function checkStarter(answer, authored, presented) {
  assert.equal(answer.node.test_id, target);
  assert.match(answer.source_revision, /^[a-f0-9]{16}$/);
  assert.equal(answer.presented_revision, presented);
  assert.match(authored.slice(answer.place.start, answer.place.end), /button testId="starter-primary"/);
}

browserTest('select-starter answers at the presented revision by test id and point', async (app, env, carrier) => {
  const { page } = carrier;
  const [x, y, presented] = await page(id => {
    const host = document.body.sessionHost;
    const box = host.node(id).getBoundingClientRect();
    return [box.x + box.width / 2, box.y + box.height / 2, host.frame().at.presented];
  }, target);
  const sample = await measuredSelection(app, env, carrier);
  const { selection: answer } = passed(sample);
  checkStarter(answer, source(app), presented);
  const point = await read(app, env, 'select', 'web', '--point', [x, y].join(','));
  assert.deepEqual(point.selection, answer);
  assert.equal(point.checkpoint, sample.checkpoint);
  assert.deepEqual(await show(app, env), answer);
  await page(() => {
    const host = document.body.sessionHost, read = host.selectionNode;
    host.selectionNode = query => {
      const result = read.call(host, query);
      if (result.Ok) result.Ok.node.test_id = 'starter-secondary';
      return result;
    };
  });
  await assert.rejects(measuredSelection(app, env, carrier), /starter-secondary/);
});

for (const [verb, args] of [['inspect', []], ['provenance', []], ['style', ['--property', 'text_color']]]) {
  browserTest(verb + ' reads an omitted target from selection', async (app, env) => {
    await command(app, env, 'select', 'web', target);
    const implicit = await read(app, env, verb, 'web', ...args);
    const explicit = await read(app, env, verb, 'web', target, ...args);
    const field = { inspect: 'text', provenance: 'nodes', style: 'chain' }[verb];
    const check = candidate => assert.deepEqual(candidate[field], explicit[field]);
    check(implicit);
    await select(app, env, 'starter-secondary');
    const wrong = await read(app, env, verb, 'web', ...args);
    assert.throws(() => check(wrong), { code: 'ERR_ASSERTION' });
  });
}

browserTest('a kept padding edit moves the selected source range', async (app, env, { page }) => {
  const first = await select(app, env, target);
  const edit = await read(app, env, 'set-style', 'web', 'starter', '--property', 'padding', '--value', '128');
  assert.equal(edit.applied, 'kept');
  const current = await show(app, env);
  const followsEdit = selection => {
    assert.deepEqual(selection.node, first.node);
    assert.equal(selection.place.start, first.place.start + 1, 'selection retained a stale range');
    assert.equal(selection.place.end, first.place.end + 1);
  };
  followsEdit(current);
  const cold = mkdtempSync(join(tmpdir(), 'selection-cold-'));
  try {
    await inStarter(cold, env, profiles.unthrottled, async fresh => {
      const rebuilt = await select(fresh, env, target);
      assert.deepEqual(rebuilt.place, current.place);
      assert.deepEqual(rebuilt.node, current.node);
      assert.equal(rebuilt.source_revision, current.source_revision);
    }, () => source(app));
  } finally {
    rmSync(cold, { recursive: true, force: true });
  }
  await page(first => {
    const host = document.body.sessionHost, read = host.selectionNode;
    host.selectionNode = query => {
      const result = read.call(host, query);
      if (result.Ok) Object.assign(result.Ok.site.source, {start: first.start, end: first.end});
      return result;
    };
  }, first.place);
  const stale = await show(app, env);
  assert.throws(() => followsEdit(stale), /selection retained a stale range/);
  assert.notEqual(current.source_revision, first.source_revision);
  checkStarter(current, source(app), await page(() => document.body.sessionHost.frame().at.presented));
});

browserTest('selection follows a shared token write and waits for cold adoption', async (app, env, { cdp, events, page }) => {
  await cdp('Emulation.setEmulatedMedia', {
    features: [{ name: 'prefers-color-scheme', value: 'light' }],
  });
  const first = await select(app, env, target);
  await page(id => {
    const readers = () => [...document.querySelectorAll('[data-testid^="shared-"],[data-testid="' + id + '"]')];
    const original = readers();
    let created = 0, changed = 0;
    const methods = ['createElement', 'createElementNS', 'createTextNode'];
    for (const method of methods) {
      const create = document[method];
      document[method] = function (...args) { created++; return create.apply(this, args); };
    }
    const observer = new MutationObserver(records => { changed += records.length; });
    observer.observe(document.body, { childList: true, subtree: true });
    self.sharedWrite = () => {
      changed += observer.takeRecords().length;
      observer.disconnect();
      for (const method of methods) delete document[method];
      const current = readers();
      return { created, changed, same: current.every((node, i) => node === original[i]),
        colors: current.map(node => getComputedStyle(node).color) };
    };
  }, target);
  const edit = await read(app, env, 'set-token', 'web', 'accent', '--value', '#245f93');
  assert.equal(edit.applied, 'kept');
  assert.deepEqual((await show(app, env)).node, first.node);
  assert.equal((await read(app, env, 'style', 'web', '--property', 'text_color')).value, '#245f93ff');
  assert.deepEqual(await page(() => self.sharedWrite()), {
    created: 0, changed: 0, same: true, colors: Array(65).fill('rgb(36, 95, 147)'),
  });

  const sessions = join(app, '.exact');
  const directories = readdirSync(sessions, { withFileTypes: true }).filter(entry => entry.isDirectory());
  assert.equal(directories.length, 1);
  const publication = join(sessions, directories[0].name, 'web', 'publication', 'index.html');
  const html = readFileSync(publication, 'utf8');
  const pair = /(<div [^>]*data-testid="first-site"[^>]*>First<\/div>)(<div [^>]*data-testid="second-site"[^>]*>Second<\/div>)/g;
  assert.equal([...html.matchAll(pair)].length, 1);
  const differing = html.replace(pair, '$2$1');
  await cdp('Page.enable');
  async function reload(document) {
    writeFileSync(publication, document);
    const { promise: ready, resolve: loaded } = Promise.withResolvers();
    const onLoad = message => { if (message.method === 'Page.loadEventFired') loaded(); };
    events.add(onLoad);
    try {
      await cdp('Page.reload', { ignoreCache: true });
      await ready;
    } finally {
      events.delete(onLoad);
    }
    assert.equal(await page(() => document.body.sessionHost.frame().at.applied), 0);
  }
  const pending = async () => assert.deepEqual(await show(app, env), { reason: 'not_mounted' },
    'cold selection waits for verified adoption');
  await reload(differing);
  const named = await command(app, env, 'inspect', 'web', target);
  assert.match(named.answer.findings[0].message, /server children differ.*open the page first/);
  await pending();
  const omitted = await command(app, env, 'inspect', 'web');
  assert.equal(omitted.answer.findings[0].id, 'session.no-target');
  assert.equal(omitted.answer.result.checkpoint, edit.checkpoint);
  await read(app, env, 'open', 'web', '/');
  assert.deepEqual((await show(app, env)).node, first.node);
  const guard = "if(hostSelectionPending())return {Err:'not_mounted'};";
  assert.equal(differing.split(guard).length, 2);
  await reload(differing.replace(guard, ''));
  await assert.rejects(pending, /cold selection waits for verified adoption/);
}, source => source
  + Array.from({ length: 64 }, (_, i) => '      text "Reader" testId="shared-' + i + '" color="control.accent"\n').join('')
  + '      text "First" testId="first-site"\n      text "Second" testId="second-site"\n');

browserTest('reopen restores the checkpoint selection after deselect', async (app, env) => {
  const { selection, checkpoint } = await read(app, env, 'select', 'web', target);
  const cleared = await read(app, env, 'deselect', 'web');
  const check = restored => {
    assert.deepEqual(restored.node, selection.node, 'checkpoint lost the selected node');
    assert.deepEqual(restored.place, selection.place);
    assert.equal(restored.source_revision, selection.source_revision);
  };
  assert.equal((await show(app, env)).reason, 'unselected');
  await read(app, env, 'reopen', 'web', cleared.checkpoint);
  const wrong = await show(app, env);
  assert.throws(() => check(wrong), /checkpoint lost the selected node/);
  await read(app, env, 'reopen', 'web', checkpoint);
  check(await show(app, env));
});

browserTest('selection follows inserted styles and a checked accent dial edit', async (app, env, { cdp, page }) => {
  const light = carrier => carrier('Emulation.setEmulatedMedia', {
    features: [{ name: 'prefers-color-scheme', value: 'light' }],
  });
  await light(cdp);
  const first = await select(app, env, target);
  const edits = [
    ['set-style', [target, '--property', 'opacity', '--value', '0.8'], 'opacity', '0.8'],
    ['set-style', [target, '--property', 'font-size', '--value', '20px'], 'font_size', '20px'],
    ['set-token', ['accent', '--value', 'light-dark(#245f93, #8ec8fa)'], 'text_color', '#245f93ff'],
  ];
  let previous = first;
  let checkpoint;
  for (const [verb, args, property, expected] of edits) {
    const before = source(app);
    const prior = previous;
    const accepted = await read(app, env, verb, 'web', ...args);
    assert.equal(accepted.applied, 'kept');
    const authored = source(app);
    const growth = Buffer.byteLength(authored) - Buffer.byteLength(before);
    if (verb === 'set-style') assert(growth > 0, 'the checked writer inserted a property');
    else assert.equal(authored, before);
    const checkRange = selected => {
      assert.deepEqual(selected.place, {
        ...prior.place,
        end: prior.place.end + growth,
      }, 'selection retained a stale authored range');
    };
    const current = await show(app, env);
    checkRange(current);
    assert.deepEqual(current.node, first.node);
    if (verb === 'set-token') assert.equal(current.source_revision, accepted.design);
    assert.notEqual(current.source_revision, prior.source_revision);
    assert(current.presented_revision > prior.presented_revision);
    checkStarter(current, authored, await page(() => document.body.sessionHost.frame().at.presented));
    const observed = await read(app, env, 'style', 'web', '--property', property);
    assert.equal(observed.target, target);
    assert.equal(observed.value, expected);
    assert.equal(observed.checkpoint, accepted.checkpoint);
    if (property === 'opacity') {
      await page(end => {
        const host = document.body.sessionHost, pick = host.selectionNode;
        host.selectionNode = function (query) {
          host.selectionNode = pick;
          const result = structuredClone(pick.call(this, query));
          result.Ok.site.source.end = end;
          return result;
        };
      }, prior.place.end);
      const stale = await show(app, env);
      assert.throws(() => checkRange(stale), /selection retained a stale authored range/);
    }
    previous = current;
    checkpoint = accepted.checkpoint;
  }
  await read(app, env, 'deselect', 'web');
  await read(app, env, 'reopen', 'web', checkpoint);
  const replay = await connect(app);
  try {
    await light(replay.cdp);
    const restored = await show(app, env);
    assert.deepEqual(restored.node, previous.node);
    assert.deepEqual(restored.place, previous.place);
    assert.equal(restored.source_revision, previous.source_revision);
    assert.equal(restored.presented_revision, await replay.page(() => document.body.sessionHost.frame().at.presented));
    for (const [, , property, expected] of edits) {
      assert.equal((await read(app, env, 'style', 'web', '--property', property)).value, expected);
    }
  } finally {
    replay.close();
  }
});

for (const [name, message] of [['absent-node', /absent-node.*(absent|not mounted)/i], [target, /starter-primary.*ambiguous/i]]) {
  browserTest(name + ' refusal leaves the selection and checkpoint intact', async (app, env, { page }) => {
    const kept = await read(app, env, 'select', 'web', 'starter-tertiary');
    const check = async () => {
      const { answer } = await command(app, env, 'select', 'web', name);
      assert.notEqual(answer.verdict, 'pass', 'invalid target was accepted');
      assert.equal(answer.findings[0].id, 'session.no-target');
      assert.match(answer.findings[0].message, message);
      assert.equal(answer.result.checkpoint, kept.checkpoint);
      assert.deepEqual(await show(app, env), kept.selection);
    };
    await check();
    await page(() => {
      const host = document.body.sessionHost;
      const original = host.selectionNode;
      const replacement = [...document.body.querySelectorAll('[data-site]')]
        .findIndex(node => node.dataset.testid === 'starter-primary');
      host.selectionNode = query => original.call(host, query.target ? {target: {node: replacement}} : query);
    });
    await assert.rejects(check, /invalid target was accepted/);
  }, source => source.replace('starter-secondary', 'starter-primary'));
}

browserTest('a hidden site is absent until the current presentation mounts it again', async (app, env) => {
  await select(app, env, target);
  await read(app, env, 'press', 'web', 'starter-secondary');
  assert.equal((await show(app, env)).reason, 'not_mounted');
  await read(app, env, 'press', 'web', 'starter-secondary');
  assert.equal((await show(app, env)).node.test_id, target);
}, source => source.replace(/( {8}button testId="starter-primary".*\n {10}text .*\n)/,
  (_, arm) => '        if count != 1\n' + arm.replace(/^/gm, '  ').trimEnd() + '\n'));

browserTest('an omitted target refuses when an intervening browser turn replaces its presentation', async (app, env, { page }) => {
  const { checkpoint, selection } = await read(app, env, 'select', 'web', target);
  assert.match((await read(app, env, 'inspect', 'web', 'node 0')).text, /Number-shaped test id/);
  await page(() => {
    const host = document.body.sessionHost, pick = host.selectionNode;
    host.selectionNode = function (query) {
      const found = pick.call(this, query);
      if (query.site) {
        host.selectionNode = pick;
        document.querySelector('[data-testid="starter-icon"]').click();
      }
      return found;
    };
  });
  const { answer } = await command(app, env, 'inspect', 'web');
  assert.equal(answer.findings[0].id, 'session.refused');
  assert.match(answer.findings[0].message, /presentation changed/);
  assert.equal(answer.result.checkpoint, checkpoint);
  assert.equal(await page(() => document.querySelector('[data-testid="starter-count"]').textContent), '1 action');
  assert.deepEqual((await show(app, env)).node, selection.node);
}, source => source + '      text "Number-shaped test id" testId="node 0"\n');

browserTest('a browser publication awaiting presentation aborts selection without advancing its checkpoint', async (app, env, { page }) => {
  const kept = await select(app, env, target);
  await page(() => { self.exactSessionHeld = true; });
  const turn = await read(app, env, 'press', 'web', 'starter-icon');
  const at = await page(() => document.body.sessionHost.frame().at);
  assert(at.applied > at.presented);
  const { answer } = await command(app, env, 'select', 'web', 'starter-secondary');
  assert.equal(answer.findings[0].id, 'session.refused');
  assert.match(answer.findings[0].message, /wait for it to present/);
  assert.equal(answer.result.checkpoint, turn.checkpoint);
  await page(() => { self.exactSessionHeld = false; });
  await read(app, env, 'press', 'web', 'starter-icon');
  assert.deepEqual((await show(app, env)).node, kept.node);
});

test('the engine retains an unanchored node through a typed spacing edit and undo', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'selection-engine-'));
  const app = join(dir, 'app');
  const run = (...args) => read(app, process.env, ...args);
  try {
    cpSync(join(root, 'apps/forma-starter'), app, { recursive: true });
    writeFileSync(join(app, 'app.contract'), source(app).replace(
      /      button\(testId="starter-icon".*\n        image\(.*\n/, ''));
    await run('open', '/');
    const line = source(app).split('\n').findIndex(line => line.includes('h1("A new workspace")')) + 1;
    const lookup = await run('lookup', 'app.contract:' + line);
    assert.equal(lookup.nodes.length, 1);
    const selected = await run('select', 'node ' + lookup.nodes[0].node);
    assert.equal(selected.selection.node.test_id, null);
    await run('set-style', 'starter', '--property', 'padding', '--value', '128');
    const edit = (await run('show')).selection;
    assert.deepEqual(edit.node, selected.selection.node);
    assert.equal(edit.place.start, selected.selection.place.start + 1);
    assert.match((await run('inspect')).text, /A new workspace/);
    await run('reopen', selected.checkpoint);
    assert.deepEqual((await run('show')).selection, selected.selection);
  } finally {
    await command(app, process.env, 'close');
    rmSync(dir, { recursive: true, force: true });
  }
});

function withOtherRoute(source) {
  return source.replace('  home "/" render=build', '  home "/" render=build\n  other "/other" render=build')
  .replace('  view:\n', '  derive current = nav.current\n  def follow(url: string):\n    nav = go(nav, url)\n  view:\n')
  .replace(/    main[\s\S]+/, home => '    view(navigationKey="{current.id}", navigate=follow):\n'
    + '      if current.name == "other":\n        text("selectionNode(", testId="other")\n      else:\n'
    + home.trimEnd().replace(/^/gm, '    ') + '\n');
}

browserTest('route changes reveal and hide the held site with the same authored name', async (app, env, { page }) => {
  const kept = await select(app, env, target);
  await read(app, env, 'open', 'web', '/other');
  assert.equal((await show(app, env)).reason, 'not_mounted');
  assert.equal(await page(() => document.querySelector('[data-testid="other"]').textContent), 'selectionNode(');
  await read(app, env, 'open', 'web', '/');
  assert.equal((await show(app, env)).node.site, kept.node.site);
}, withOtherRoute);

test('selection visits are bounded at two sizes and refuse a whole-tree held read', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'selection-work-'));
  try {
    const env = browserEnv(dir);
    const readings = [];
    const configurations = [
      ['single route', source => source],
      ['two routes and a scroll container', source => withOtherRoute(source.replace(
        'testId="starter", padding=12', 'testId="starter", padding=12, height=320, overflow-y="scroll"'))],
    ];
    for (const [configuration, prepare] of configurations) {
      const first = readings.length;
      for (const extra of [0, 128]) {
        await inStarter(dir, env, profiles.unthrottled, async (app, { page }) => {
          const n = await page(() => {
            const root = document.body, host = root.sessionHost;
            const nodes = root.querySelectorAll('[data-site]').length;
            const query = root.querySelectorAll, pick = host.selectionNode;
            const evaluate = document.evaluate, closest = Element.prototype.closest;
            self.selectionReads = [];
            host.selectionNode = function (candidate) {
              const all = { queries: 0, visits: 0 };
              const declaration = { queries: 0, visits: 0 };
              root.querySelectorAll = function (selector) {
                const list = query.call(this, selector);
                if (!selector.startsWith('[data-site')) return list;
                const work = selector === '[data-site]' ? all : declaration;
                work.queries++;
                return new Proxy(list, { get(list, key) {
                  if (/^\d+$/.test(String(key))) work.visits++;
                  return key === Symbol.iterator ? Array.prototype.values : Reflect.get(list, key, list);
                }});
              };
              let xpath = 0, candidates = 0;
              Element.prototype.closest = function (selector) {
                if (selector === '[hidden],[inert]') candidates++;
                return closest.call(this, selector);
              };
              document.evaluate = function (...args) {
                xpath++;
                return evaluate.apply(this, args);
              };
              const started = performance.now();
              try {
                if (self.wholeTreeSelection) {
                  for (const node of root.querySelectorAll('[data-site]')) void node.dataset.site;
                }
                return pick.call(this, candidate);
              } finally {
                self.selectionReads.push({ all, declaration, xpath, candidates, ms: performance.now() - started });
                root.querySelectorAll = query;
                document.evaluate = evaluate;
                Element.prototype.closest = closest;
              }
            };
            return nodes;
          });
          assert.equal(await page(() => document.querySelectorAll('[data-testid^="work-"]').length), extra);
          const counts = () => page(() => self.selectionReads);
          const count = (row, selecting) => {
            assert.equal(row.xpath, 0, 'selection used XPath to enumerate the presentation');
            assert.equal(row.all.queries, selecting ? 1 : 0, 'unexpected number of whole-tree enumerations');
            assert.equal(row.all.visits, selecting ? n : 0, JSON.stringify({ n, ...row }));
            assert.deepEqual(row.declaration, { queries: 0, visits: 0 });
            assert.equal(row.candidates, selecting ? 2 : 1, 'mounted candidates examined');
          };
          assert.equal((await select(app, env, target)).node.test_id, target);
          assert.equal((await show(app, env)).node.test_id, target);
          await read(app, env, 'press', 'web', 'starter-icon');
          await read(app, env, 'deselect', 'web');
          const rows = await counts();
          assert.equal(rows.length, 2, 'turn and deselect should resolve no selection');
          count(rows[0], true);
          count(rows[1], false);
          readings.push({ configuration, n, select: rows[0], current: rows[1] });
          assert.equal((await select(app, env, target)).node.test_id, target);
          await page(() => { self.wholeTreeSelection = true; });
          assert.equal((await show(app, env)).node.test_id, target);
          const seeded = (await counts()).at(-1);
          assert.throws(() => count(seeded, false), /unexpected number of whole-tree enumerations/);
        }, source => prepare(source + Array.from({ length: extra }, (_, i) => '      text("work", testId="work-' + i + '")\n').join('')));
      }
      assert(readings[first + 1].n >= 8 * readings[first].n, JSON.stringify(readings));
    }
    console.info('selection work', JSON.stringify(readings));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}, 30_000);

test('only the resident development publication has a selection surface', async () => {
  const surface = () => typeof document.body.sessionHost?.selectionNode;
  const check = async read => assert.equal(await read(surface), 'undefined', 'selection appeared on the page');
  const dir = mkdtempSync(join(tmpdir(), 'selection-release-'));
  let browser;
  try {
    const app = join(dir, 'app');
    cpSync(join(root, 'apps/forma-starter'), app, { recursive: true });
    const { executable, unavailable } = configuredBrowser();
    assert(!unavailable, unavailable);
    browser = await chromium.launch({ executablePath: executable, args: ['--no-sandbox'] });
    for (const development of [false, true]) {
      const out = join(dir, development ? 'development' : 'release');
      await read(app, process.env, '--static-web', 'build', '.', '--out', out, ...(development ? ['--dev'] : []));
      const html = readFileSync(join(out, 'index.html'));
      const server = Bun.serve({ hostname: '127.0.0.1', port: 0, fetch: () =>
        new Response(html, { headers: { 'Content-Type': 'text/html' } }) });
      const page = await browser.newPage();
      try {
        await page.goto(server.url.href);
        await check(fn => page.evaluate(fn));
        if (!development) {
          await page.getByText('Start a task').click({ timeout: 2000 });
          assert.equal(await page.getByText('1 action', { exact: true }).textContent({ timeout: 2000 }), '1 action');
          await check(fn => page.evaluate(fn));
        }
      } finally {
        await page.close();
        server.stop(true);
      }
    }
    await inStarter(dir, browserEnv(dir), profiles.unthrottled, (_, { page }) =>
      assert.rejects(() => check(page), /selection appeared on the page/));
  } finally {
    await browser?.close();
    rmSync(dir, { recursive: true, force: true });
  }
}, 15_000);
