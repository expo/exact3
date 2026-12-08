import assert from 'node:assert/strict';
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'bun:test';
import { browserEnv, command, passed, root } from './web-browser.mjs';
import { inStarter, profiles, workload } from './web-reading.mjs';

const target = workload.step.find(row => row.id === 'select-starter').node;
const read = (app, env, ...args) => command(app, env, ...args).then(passed);
const show = async (app, env) => (await read(app, env, 'show', 'web')).selection;
const select = async (app, env, ...args) => (await read(app, env, 'select', 'web', ...args)).selection;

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

browserTest('a short paint edit shifts named and selected declaration ranges together', async (app, env, { page }) => {
  const initial = await select(app, env, 'starter-secondary');
  await page(() => {
    const host = document.body.sessionHost, set = host.setTokens;
    host.setTokens = function (styles, sites, ...rest) {
      self.selectionShift = Array.isArray(sites) ? null : sites.delta;
      return set.call(this, styles, sites, ...rest);
    };
  });
  await read(app, env, 'set-style', 'web', 'starter-primary', '--property', 'opacity', '--value', '0.8');
  assert.equal(await page(() => self.selectionShift), 2, 'the edit uses the short path');
  const named = await read(app, env, 'inspect', 'web', 'starter-secondary');
  const current = await show(app, env);
  assert.equal(named.place.start, initial.place.start + 2);
  assert.equal(current.place.start, named.place.start, 'show retained an old range');
  assert.equal(current.place.end, named.place.end);
  assert.notEqual(current.source_revision, initial.source_revision);
  const inspected = await read(app, env, 'inspect', 'web');
  assert.deepEqual(inspected.place, named.place);
  assert.equal(inspected.text, named.text);
}, text => text.replace('testId="starter-primary"', 'testId="starter-primary", opacity=1'));

const importedSiblings = order => 'component Part:\n  view:\n    column:\n' +
  order.map(id => '      text("' + id + '", testId="' + id + '")\n').join('');

browserTest('web inspect refuses a range from a changed import', async (app, env) => {
  await select(app, env, 'a');
  assert.match((await read(app, env, 'inspect', 'web')).text, /text\("a"/);
  writeFileSync(join(app, 'part.contract'), importedSiblings(['b', 'a']));
  for (const target of [[], ['a']]) {
    const { answer } = await command(app, env, 'inspect', 'web', ...target);
    assert.notEqual(answer.verdict, 'pass', JSON.stringify(answer.result));
    assert.match(answer.findings[0].message, /part\.contract.*reopen/i);
  }
}, (text, app) => {
  writeFileSync(join(app, 'part.contract'), importedSiblings(['a', 'b']));
  return 'use { Part } from "./part.contract"\n' + text + '      Part()\n';
});

browserTest('point selection refuses a nested publication with the same site number', async (app, env, { page }) => {
  const collision = (await select(app, env, target)).node.site;
  assert(collision > 0);
  await read(app, env, 'press', 'web', 'starter-secondary');
  assert.equal((await show(app, env)).reason, 'not_mounted');
  const kept = await read(app, env, 'select', 'web', 'starter');
  const nested = join(app, 'nested');
  cpSync(join(root, 'apps/forma-starter'), nested, { recursive: true });
  writeFileSync(join(nested, 'app.contract'), [
    'component App:',
    '  view:',
    '    column:',
    ...Array.from({ length: collision - 1 }, () => '      text("Pad")'),
    '      button(testId="inner", aria-label="Inner", width=100, height=50)',
    '',
  ].join('\n'));
  const out = join(nested, 'out');
  await read(nested, env, '--static-web', 'build', '.', '--out', out, '--dev', '--fragment', 'nested-selection');
  const html = readFileSync(join(out, 'index.html'), 'utf8');
  const [x, y, site] = await page(html => {
    const mount = document.createElement('div');
    mount.id = 'nested-selection';
    mount.style = 'position:fixed;top:20px;left:20px;z-index:10';
    document.body.append(mount);
    mount.innerHTML = html;
    const inert = mount.querySelector('script');
    const script = document.createElement('script');
    script.text = inert.text;
    inert.replaceWith(script);
    const opened = mount.sessionHost?.open('/');
    if (opened?.Ok !== '/') throw Error('The fragment did not open: ' + JSON.stringify(opened));
    const inner = mount.querySelector('[data-testid="inner"]');
    const outer = document.querySelector('[data-testid="starter"]');
    assertOwner(inner, outer);
    const outerWithSite = [...document.body.querySelectorAll('[data-site]')]
      .find(node => !mount.contains(node) && node.dataset.site === inner.dataset.site);
    if (outerWithSite) throw Error('the outer declaration must be unmounted');
    const box = inner.getBoundingClientRect();
    return [box.x + box.width / 2, box.y + box.height / 2, Number(inner.dataset.site)];

    function assertOwner(inner, outer) {
      if (!inner._hostStyleOwner || inner._hostStyleOwner === outer._hostStyleOwner)
        throw Error('the inner element must carry a distinct publication owner');
    }
  }, html);
  assert.equal(site, collision, 'the fixture collides with the outer declaration’s site');
  const { answer } = await command(app, env, 'select', 'web', '--point', [x, y].join(','));
  assert.notEqual(answer.verdict, 'pass', JSON.stringify(answer.result));
  assert.match(answer.findings[0].message, /another publication/);
  assert.equal(answer.result.checkpoint, kept.checkpoint);
  assert.deepEqual(await show(app, env), kept.selection);
}, text => text.replace(/( {8}button\(testId="starter-primary".*\n {10}text\(.*\n)/,
  (_, arm) => '        if count != 1:\n' + arm.replace(/^/gm, '  ').trimEnd() + '\n'));

for (const [verb, args] of [['inspect', []], ['style', ['--property', 'text_color']]]) {
  browserTest(verb + ' refuses when a DOM removal reuses the selected index', async (app, env, { page }) => {
    const kept = await select(app, env, target);
    const checkpoint = (await read(app, env, 'show', 'web')).checkpoint;
    const before = await page(() => {
      const host = document.body.sessionHost, pick = host.selectionNode;
      host.selectionNode = function (query) {
        const found = pick.call(this, query);
        if (query.site && found.Ok) {
          host.selectionNode = pick;
          document.body.querySelectorAll('[data-site]')[found.Ok.node.node].remove();
        }
        return found;
      };
      return host.selectionRevision();
    });
    const { answer } = await command(app, env, verb, 'web', ...args);
    assert.notEqual(answer.verdict, 'pass', JSON.stringify(answer.result));
    assert.match(answer.findings[0].message, /selected node changed/);
    assert.equal(answer.result.checkpoint, checkpoint);
    assert.deepEqual(await page(() => document.body.sessionHost.selectionRevision()), before);
    assert.equal(await page(index => document.body.querySelectorAll('[data-site]')[index].dataset.testid,
      kept.node.node), 'starter-secondary');
  });
}

browserTest('web selection resolves the authored range after a plan site is renumbered', async (app, env, { page }) => {
  const kept = await select(app, env, target);
  const nextSite = await page(id => {
    const host = document.body.sessionHost;
    const first = host.node(id), second = host.node('starter-secondary');
    const from = Number(first.dataset.site), to = Number(second.dataset.site);
    const sites = [];
    sites[from] = host.inspect('starter-secondary');
    sites[to] = host.inspect(id);
    [first.dataset.site, second.dataset.site] = [to, from];
    host.setTokens({}, sites);
    return to;
  }, target);
  const current = await show(app, env);
  assert.equal(current.node.test_id, target, 'the former site number now belongs to a neighbour');
  assert.equal(current.node.site, nextSite);
  assert.deepEqual(current.place, kept.place);
});

browserTest('a point on generated button text selects the authored button', async (app, env, { page }) => {
  const picked = await select(app, env, 'shorthand');
  const point = await page(() => {
    const child = document.querySelector('[data-testid="shorthand"] [data-site]');
    const box = child.getBoundingClientRect();
    return [box.x + box.width / 2, box.y + box.height / 2].join(',');
  });
  assert.deepEqual(await select(app, env, '--point', point), picked);
  assert.deepEqual(await show(app, env), picked);
}, text => text + '      button("Shorthand", testId="shorthand")\n');

browserTest('a kept style insertion carries the selected imported declaration', async (app, env, { page }) => {
  const initial = await select(app, env, 'imported');
  assert.equal(initial.place.file, 'part.contract');
  const root = readFileSync(join(app, 'app.contract'), 'utf8');
  await read(app, env, 'set-style', 'web', 'imported', '--property', 'opacity', '--value', '0.5');
  const current = await show(app, env);
  assert.equal(current.node?.test_id, 'imported', JSON.stringify(current));
  assert.deepEqual(current.place, { ...initial.place, end: initial.place.end + ' opacity=0.5'.length });
  assert.notEqual(current.source_revision, initial.source_revision);
  const inspected = await read(app, env, 'inspect', 'web');
  assert.deepEqual([inspected.place.file, inspected.place.start, inspected.place.end],
    [current.place.file, current.place.start, current.place.end]);
  assert.match(inspected.text, /testId="imported" opacity=0.5/);
  const style = await read(app, env, 'style', 'web', '--property', 'opacity');
  assert.equal(style.value, '0.5');
  assert.equal(await page(() => getComputedStyle(document.querySelector('[data-testid="imported"]')).opacity), '0.5');
  assert.equal(readFileSync(join(app, 'app.contract'), 'utf8'), root);
  assert.match(readFileSync(join(app, 'part.contract'), 'utf8'), /opacity=0.5/);
}, (text, app) => {
  writeFileSync(join(app, 'part.contract'), 'component Part:\n  view:\n    text("Imported", testId="imported")\n');
  return 'use { Part } from "./part.contract"\n' + text + '      Part()\n';
});

browserTest('a kept style insertion follows the selected heading through its child range', async (app, env, { page }) => {
  const initial = await select(app, env, 'heading');
  assert.deepEqual(await page(() => {
    const heading = document.querySelector('[data-testid="heading"]');
    return [heading.tagName, heading.firstElementChild.textContent];
  }), ['H1', 'Child']);
  await read(app, env, 'set-style', 'web', 'heading', '--property', 'opacity', '--value', '0.5');
  const current = await show(app, env);
  assert.equal(current.node?.test_id, 'heading', JSON.stringify(current));
  assert.deepEqual(current.place, { ...initial.place, end: initial.place.end + ' opacity=0.5'.length });
  const inspected = await read(app, env, 'inspect', 'web');
  assert.deepEqual([inspected.place.file, inspected.place.start, inspected.place.end],
    [current.place.file, current.place.start, current.place.end]);
  assert.match(inspected.text, /testId="heading" opacity=0.5\n\s+text "Child"/);
}, text => text + '      column(role="heading", aria-level=1, testId="heading"):\n        text("Child")\n');

browserTest('a bound style refusal keeps the selection, range and publication revisions', async (app, env, { page }) => {
  const initial = await read(app, env, 'select', 'web', 'starter-primary');
  const before = await page(() => document.body.sessionHost.selectionRevision());
  const source = readFileSync(join(app, 'app.contract'), 'utf8');
  const { answer } = await command(app, env, 'set-style', 'web', 'starter-primary', '--property', 'color', '--value', '#335577');
  assert.notEqual(answer.verdict, 'pass');
  assert.match(answer.findings[0].message, /binds .*color.*control\.accent/);
  assert.equal(answer.result.checkpoint, initial.checkpoint);
  assert.deepEqual(await show(app, env), initial.selection);
  assert.deepEqual(await page(() => document.body.sessionHost.selectionRevision()), before);
  assert.equal(readFileSync(join(app, 'app.contract'), 'utf8'), source);
});
