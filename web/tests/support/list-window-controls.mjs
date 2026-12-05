import { expect, test } from 'bun:test';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { suiteBrowser } from '../../../tools/browser/launch.mjs';
import { once, rejectionMessage } from './differential.mjs';
import { registerWindowEdits } from './list-window-edits.mjs';

const findItem = "const next=rows[keys.get(slot.dataset.k.slice(2))];";
const patchItem = 'patch(slot,[row]);';

function source(size, port, rowHeight, checked, count) {
  const scroll = port === 'element' ? 'height=160 overflow-y="auto"' :
    'display="block" max-height="none"';
  return `component App
  state checked = ${checked}
  state count = ${count}
  state caption = "Rows"
  state unrelated = 0
  state divisor = 0
  action write
    checked = true
    count = count + 1
  action refuse
    checked = false
    count = 1 / divisor
  action relabel
    caption = "Results"
  action quiet
    unrelated = unrelated + 1
  view
    column
      button press=write testId="write"
        text "Write"
      button press=refuse testId="refuse"
        text "Refuse"
      button press=relabel testId="relabel"
        text "Relabel"
      button press=quiet testId="quiet"
        text \`\${unrelated}\`
      text \`\${checked}:\${count}\` testId="accepted"
      list listStyle="none" virtualized=true estimated-item-height=96 aria-label=caption testId="list" ${scroll}
        for row in [${Array.from({length:size}, (_, i) => i)}] key=row
          column height=${rowHeight} testId="row"
            input type="checkbox" checked=checked aria-label="Mark"
            text \`\${count}\` testId="row-count"
`;
}

function publish(cli, fixture, body, mode, name) {
  const app = join(fixture, 'app');
  writeFileSync(join(app, 'app.contract'), body);
  const output = join(fixture, name);
  const args = [cli, '--static-web', 'build', app, '--out', output, '--json'];
  if (mode === 'development') args.push('--dev');
  const result = Bun.spawnSync(args);
  expect(result.exitCode, String(result.stdout) + String(result.stderr)).toBe(0);
  return Bun.file(join(output, 'index.html')).text();
}

function countWork(html) {
  html = once(html, 'function windowRows(node,row){', after => after + 'mountedControlWork.windows++;');
  html = once(html, findItem, 'mountedControlWork.visits++;' + findItem);
  html = once(html, 'function windowPatchItem(slot,row){', after => after + 'mountedControlWork.attempts++;');
  return once(html, patchItem, 'mountedControlWork.patches++;' + patchItem);
}

async function checkMounted({cli, engine}, mode, size, port, rowHeight, change = html => html) {
  const fixture = mkdtempSync(join(tmpdir(), 'window-controls-'));
  const options = [size, port, rowHeight];
  let server, page, browser;
  try {
    mkdirSync(join(fixture, 'app'));
    writeFileSync(join(fixture, 'app', 'app.json'),
      '{"name":"Window Controls","app":{"id":"dev.exact.web.window-controls","name":"Window Controls"}}');
    let live = await publish(cli, fixture, source(...options, false, 0), mode, 'live');
    if (mode === 'development') live = countWork(live);
    live = change(live);
    const restored = await publish(cli, fixture, source(...options, true, 1), mode, 'restored');
    server = Bun.serve({hostname:'127.0.0.1',port:0, fetch: request => {
      const path = new URL(request.url).pathname;
      const body = path === '/' ? live : path === '/live' ? restored :
        restored.replace(/<script\b[^>]*>[\s\S]*?<\/script>/g, '');
      return new Response(body, {headers:{'content-type':'text/html'}});
    }});
    browser = await suiteBrowser(engine);
    page = await browser.newPage({viewport:{width:420,height:160}});
    if (mode === 'development') await page.addInitScript(() => {
      window.mountedControlWork = {windows:0,visits:0,attempts:0,patches:0};
    });
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    const locator = '[aria-posinset="1"] > [data-testid=row]';
    const open = async path => {
      await page.goto(new URL(path, server.url).href);
      await page.waitForSelector(locator);
    };
    const snapshot = id => page.evaluate(id => {
      if (id) document.querySelector(`[data-testid=${id}]`).click();
      const row = document.querySelector('[aria-posinset="1"] > [data-testid=row]');
      const discovered = document.querySelector('[data-testid=list]').windowRowWork?.discovered;
      const seen = [document.querySelector('[data-testid=accepted]').textContent,
        row?.querySelector('input').checked,
        row?.querySelector('[data-testid=row-count]').textContent];
      return { seen, work:window.mountedControlWork && { ...window.mountedControlWork, discovered } };
    }, id);
    const settled = () => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    const delta = (before, after) => Object.fromEntries(
      Object.keys(before).map(key => [key, after[key] - before[key]]));
    await open('/');
    await settled();
    expect((await snapshot()).seen).toEqual(['false:0',false,'0']);
    await page.evaluate(selector => { window.previousRow = document.querySelector(selector); }, locator);
    const mounted = await page.locator('[aria-posinset]').count();
    expect(mounted).toBeGreaterThan(0);
    expect(mounted).toBeLessThan(size);
    const before = (await snapshot()).work;
    const started = performance.now();
    const written = await snapshot('write');
    expect(written.seen, 'mounted row and accepted state agree in the write task')
      .toEqual(['true:1',true,'1']);
    const elapsedMs = performance.now() - started;
    await settled();
    const after = (await snapshot()).work;
    const quietStarted = performance.now();
    await snapshot('quiet');
    const quietMs = performance.now() - quietStarted;
    await settled();
    const quietResult = await snapshot();
    const labelStarted = performance.now();
    const labelResult = await snapshot('relabel');
    const labelMs = performance.now() - labelStarted;
    await settled();
    const labelSettled = await snapshot();
    const refused = await snapshot('refuse');
    expect(refused.seen, 'a refused write preserves the accepted row')
      .toEqual(['true:1',true,'1']);
    expect(await page.getByTestId('quiet').textContent()).toBe('1');
    expect(await page.getByTestId('list').getAttribute('aria-label')).toBe('Results');
    let counts;
    if (before) {
      const task = delta(before, written.work), frame = delta(written.work, after);
      expect(refused.work, 'a refused write performs no window work').toEqual(labelSettled.work);
      expect(task.windows).toBe(1);
      expect(task.discovered, 'one key scan across the list changed by the write').toBe(size);
      expect(task.visits, 'one visit per mounted row in the write task').toBe(mounted);
      expect(task.attempts).toBeLessThanOrEqual(mounted);
      expect(task.patches).toBe(mounted);
      expect(frame.attempts, 'at most one content check per slot on the frame').toBeLessThanOrEqual(mounted);
      expect(frame.patches, 'the placement frame does not replay the row write').toBe(0);
      expect(frame.discovered).toBe(0);
      const quiet = delta(after, quietResult.work), label = delta(quietResult.work, labelResult.work);
      expect(quiet, 'a scalar outside the list dependencies visits no window').toEqual({windows:0,visits:0,attempts:0,patches:0,discovered:0});
      expect(label.discovered).toBeLessThanOrEqual(size);
      expect(label.visits).toBeLessThanOrEqual(mounted);
      expect(label.attempts).toBeLessThanOrEqual(mounted);
      expect(label.patches).toBe(0);
      const labelFrame = delta(labelResult.work, labelSettled.work);
      expect(labelFrame.attempts).toBeLessThanOrEqual(mounted);
      expect(labelFrame.patches).toBe(0);
      expect(labelFrame.discovered).toBe(0);
      counts = {task,frame,quiet,quietMs,label,labelFrame,labelMs};
    }
    const scroll = offset => page.evaluate(({offset, element}) =>
      (element ? document.querySelector('[data-testid=list]') : document.scrollingElement).scrollTop = offset,
    {offset, element:port === 'element'});
    await scroll(size * 96);
    await page.waitForSelector(locator, {state:'detached'});
    await scroll(0);
    await page.waitForSelector(locator);
    expect(await page.evaluate(selector => !window.previousRow.isConnected &&
      document.querySelector(selector) !== window.previousRow, locator)).toBe(true);
    expect((await snapshot()).seen, 'the remounted row reads the accepted value')
      .toEqual(['true:1',true,'1']);
    for (const path of ['/cold','/live']) {
      await open(path);
      expect((await snapshot()).seen).toEqual(['true:1',true,'1']);
    }
    expect(errors).toEqual([]);
    console.info(JSON.stringify({mode,size,port,rowHeight,mounted,counts,elapsedMs}));
  } finally {
    await page?.context().close();
    await browser?.close();
    server?.stop(true);
    rmSync(fixture, {recursive:true,force:true});
  }
}

async function checkUnread({cli, engine}, mode, editable, seed = false) {
  const fixture = mkdtempSync(join(tmpdir(), 'window-unread-'));
  let server, page, browser;
  try {
    mkdirSync(join(fixture, 'app'));
    writeFileSync(join(fixture, 'app', 'app.json'),
      '{"name":"Window Controls","app":{"id":"dev.exact.web.window-controls","name":"Window Controls"}}');
    let app = once(source(8, 'element', 96, false, 0), 'count = count + 1', 'count = 1');
    app = once(app, 'input type="checkbox" checked=checked aria-label="Mark"',
      'input value=`${count}` aria-label="Draft" testId="draft"' + (editable ? ' readonly=false' : ''));
    const html = await publish(cli, fixture, app, mode, 'live');
    server = Bun.serve({hostname:'127.0.0.1',port:0, fetch: request => new Response(
      new URL(request.url).pathname === '/cold' ? html.replace(/<script\b[^>]*>[\s\S]*?<\/script>/g, '') : html,
      {headers:{'content-type':'text/html'}})});
    browser = await suiteBrowser(engine);
    page = await browser.newPage();
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.goto(server.url.href);
    const draft = page.locator('[aria-posinset="1"] [data-testid=draft]');
    const press = () => page.getByTestId('write').evaluate(button => button.click());
    await press();
    expect(await draft.inputValue()).toBe('1');
    if (seed) await draft.evaluate(node => { node.readOnly = false; });
    await draft.focus();
    await draft.evaluate(node => node.setSelectionRange(node.value.length, node.value.length));
    await draft.press('g');
    await press();
    expect(await draft.inputValue(), 'typing changes only an explicitly editable field')
      .toBe(editable ? '1g' : '1');
    expect(await draft.evaluate(node => node.readOnly)).toBe(!editable);
    await page.goto(new URL('/cold', server.url).href);
    expect(await draft.evaluate(node => node.readOnly)).toBe(!editable);
    expect(errors).toEqual([]);
  } finally {
    await page?.context().close();
    await browser?.close();
    server?.stop(true);
    rmSync(fixture, {recursive:true,force:true});
  }
}

export function registerMountedControls(options) {
  registerWindowEdits(options);
  for (const mode of ['release','development']) {
    for (const port of ['element','document']) {
      for (const [shape, rowHeight] of [['proven',96],['measured','(row % 2 == 0 ? 96 : 104)']]) {
        test(`${mode} ${port} ${shape} mounted controls commit and remount`, async () => {
          for (const size of [8,64]) await checkMounted(options, mode, size, port, rowHeight);
        });
      }
    }
    test(`${mode} seed defers mounted controls past the event task`, async () => {
      const defer = html => once(html,'windowPatchItem(slot,next);','requestAnimationFrame(()=>windowPatchItem(slot,next));');
      expect(await rejectionMessage(checkMounted(options, mode, 8, 'element', 96, defer)))
        .toMatch('mounted row and accepted state agree in the write task');
    });
    test(`${mode} unread window text is readonly by default`, async () => {
      await checkUnread(options, mode, false);
      await checkUnread(options, mode, true);
      expect(await rejectionMessage(checkUnread(options, mode, false, true)))
        .toMatch('typing changes only an explicitly editable field');
    });
  }
  test('seed visits unrealized rows for a mounted control write', async () => {
    const overwork = html => once(html, findItem,
      'for(const retained of rows){keys.get(retained.key);mountedControlWork.visits++;}' + findItem);
    expect(await rejectionMessage(checkMounted(options, 'development', 64, 'element', 96, overwork)))
      .toMatch('one visit per mounted row in the write task');
  });
}
