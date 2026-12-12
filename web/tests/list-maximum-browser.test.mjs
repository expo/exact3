import { afterAll, beforeAll, expect, test } from 'bun:test';
import { existsSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { decodePng } from '../../tools/browser/png.mjs';
import { suiteBrowser } from '../../tools/browser/launch.mjs';
import { tool } from '../../tools/browser/paths.mjs';
import { fixtureReady } from './support/browser.mjs';
import { once } from './support/differential.mjs';

const root = resolve(import.meta.dir, '../..');
const cli = process.env.EXACT_LIST_MAXIMUM_CLI ?? tool(root, 'exact', ['-p', 'exact-cli', '--bin', 'exact']);
const replies = `type Row = { id: number }
source load() -> Row[2]:
  url "https://bounds.example/rows"
source post() -> number[2]:
  url "https://bounds.example/save"
  method "POST"
component App:
  resource rows = load() as shape Row[2] else empty()
  mutation saved as shape number[2]
  action save:
    send saved = post()
  view:
    column:
      text rows.length.toString() testId="rows"
      text (match failure(rows) { case some(why) => why.code, case none => "ok" }) testId="resource"
      text pending(saved).toString() testId="pending"
      text (match failure(saved) { case some(why) => why.message, case none => "" }) testId="mutation-message"
      text (match failure(saved) { case some(why) => why.code, case none => "ok" }) testId="mutation"
      text (match saved { case some(value) => value.length.toString(), case none => "none" }) testId="saved"
      button press=save testId="save":
        text "Save"
`;
const state = `routes nav:
  home "/"
  notfound render=build
component App:
  state before = "initial"
  state tags: string[2] = ["initial"]
  action submit:
    before = before
  action edit(value: string):
    before = value
  action capture:
    before = "changed"
    tags = searchParam(top(nav), "tags").split(",")
  view:
    column:
      input value=before input=edit submit=submit aria-label="Before" testId="edit"
      text before testId="before"
      text tags.join(",") testId="tags"
      text "restore(saved.slots); visitRecord() function array(v)" testId="literal"
      button press=capture testId="capture":
        text "Capture"
`;
function ownedVisit(source) {
  const routed = once(source, '  home "/"', '  tab home "/"');
  const view = once(routed, 'component App:\n', `component App:
  view:
    column:
      for tab in nav.tabs key=tab.name:
        for visit in tab.stack key=visit.id:
          column navigationKey=\`\${visit.id}\`:
            Visit(query=searchParam(top(nav), "tags"))
component Visit:
  props:
    query: string
`);
  return once(view, 'tags = searchParam(top(nav), "tags").split(",")', 'tags = query.split(",")');
}
let browser, work;
beforeAll(async () => {
  work = mkdtempSync(join(tmpdir(), 'exact-list-maximum-'));
  browser = await suiteBrowser('chromium');
});
afterAll(async () => {
  await browser?.close();
  if (work) rmSync(work, { recursive: true, force: true });
});

function build(name, source, dev, inputs = {}) {
  const app = join(work, name);
  mkdirSync(app);
  writeFileSync(join(app, 'app.json'), '{"name":"Bounds","app":{"id":"dev.exact.bounds","name":"Bounds"}}');
  writeFileSync(join(app, 'app.contract'), source);
  for (const [file, bytes] of Object.entries(inputs)) {
    const path = join(app, file);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, bytes);
  }
  const out = join(app, 'out');
  const result = Bun.spawnSync([cli, '--static-web', 'build', app, '--out', out, '--json', ...(dev ? ['--dev'] : [])], { cwd: root });
  return { result, out };
}

function publish(name, source, dev) {
  const { result, out } = build(name, source, dev);
  expect(result.exitCode, result.stdout.toString() + result.stderr.toString()).toBe(0);
  return readFileSync(join(out, 'index.html'), 'utf8');
}

async function visit(html, run, answer) {
  let content, page;
  const server = Bun.serve({ hostname: '127.0.0.1', port: 0,
    fetch: request => answer?.(new URL(request.url).pathname)
      ?? new Response(content, { headers: { 'content-type': 'text/html' } }),
  });
  try {
    content = typeof html === 'function' ? html(server.url.origin) : html;
    page = await browser.newPage();
    await run(page, server.url);
  }
  finally {
    await page?.context().close();
    server.stop(true);
  }
}

const read = (page, id) => page.getByTestId(id).textContent();
for (const engine of ['chromium', 'firefox']) {
  test(`a native color well fills its cell and keeps keyboard focus in ${engine}`, async () => {
    const html = publish(`color-well-${engine}`, `component App:
  view:
    column:
      input type="color" value="#235dac" aria-label="Tint" width=26 height=26 appearance="none" padding=0 border-width=0:
        ::color-swatch:
          border-width=0
          border-radius=0
      input type="color" disabled=true aria-label="Locked"
      button "Next"
`, false);
    const host = await suiteBrowser(engine);
    const page = await host.newPage({ deviceScaleFactor: 1 });
    try {
      await page.setContent(html);
      const field = page.getByLabel('Tint');
      const { width, height, data } = decodePng(await field.screenshot());
      expect([width, height]).toEqual([26, 26]);
      for (const [x, y] of [[1, 1], [24, 1], [13, 13], [1, 24], [24, 24]]) {
        const offset = (y * width + x) * 4;
        expect(Array.from(data.subarray(offset, offset + 4))).toEqual([35, 93, 172, 255]);
      }
      await page.keyboard.press('Tab');
      expect(await field.evaluate(n => n.type === 'color' && n.matches(':focus-visible'))).toBe(true);
      await page.keyboard.press('Tab');
      expect(await page.getByRole('button').evaluate(n => n === document.activeElement)).toBe(true);
      expect(await page.getByLabel('Locked').isDisabled()).toBe(true);
    } finally {
      await page.context().close();
      await host.close();
    }
  });
}
for (const engine of ['chromium', 'firefox']) {
  test(`a keyed native range paints the shared value in ${engine}`, async () => {
    const html = publish(`slider-${engine}`, `component App:
  state gain = 4.25
  action edit(value: number):
    gain = value
  action amount(value: string):
    gain = match parseNumber(value) { case some(v) => v, case none => gain }
  action reset:
    gain = 8
  view:
    column:
      for row in [1] key=row:
        input type="range" min="0" max="10" step="0.25" value=gain input=edit aria-label="Gain" width=120 height=26:
          ::slider-track:
            height=4
            background-color="#112233"
          ::slider-fill:
            background-color="#ee2200"
          ::slider-thumb:
            width=12
            background-color="#3344ff"
      input type="number" value=gain.toString() input=amount aria-label="Amount"
      button "Reset" press=reset
      text gain.toString()
`, false);
    const host = await suiteBrowser(engine);
    try {
      const page = await host.newPage({ deviceScaleFactor: 1 });
      await page.setContent(html);
      const range = page.getByLabel('Gain');
      const amount = page.getByLabel('Amount');
      async function check(value) {
        expect(await range.inputValue()).toBe(String(value));
        expect(await amount.inputValue()).toBe(String(value));
        const { width, height, data } = decodePng(await range.screenshot());
        expect([width, height]).toEqual([120, 26]);
        const center = Math.round(6 + (width - 12) * value / 10);
        const color = x => {
          const offset = (Math.floor(height / 2) * width + x) * 4;
          return Array.from(data.subarray(offset, offset + 3));
        };
        expect(color(center)).toEqual([51, 68, 255]);
        if (center > 10) expect(color(center - 8)).toEqual([238, 34, 0]);
        if (center < width - 10) expect(color(center + 8)).toEqual([17, 34, 51]);
      }
      await check(4.25);
      await range.press('ArrowRight');
      await check(4.5);
      await range.press('End');
      await check(10);
      await range.press('Home');
      await check(0);
      const box = await range.boundingBox();
      await page.mouse.move(box.x + 6, box.y + box.height / 2);
      await page.mouse.down();
      await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
      await page.mouse.up();
      await check(5);
      await amount.fill('2.5');
      await check(2.5);
      await page.getByRole('button').click();
      await check(8);
    } finally {
      await host.close();
    }
  });
}
test('modal backdrop tint and blur stay behind the dialog across Escape and reopen', async () => {
  const source = `component App:
  action show:
    showModal("library")
  view:
    column:
      button "Open" press=show
      view backdrop-filter="blur(4px)" testId="preview":
        text "Preview"
      dialog id="library":
        ::backdrop:
          background-color="#33333380"
          backdrop-filter="blur(6px)"
        input aria-label="Search"
`;
  const html = publish('backdrop', source, false);
  await visit(html, async (page, url) => {
    await page.goto(url.href);
    const open = page.getByRole('button');
    const dialog = page.getByRole('dialog');
    await page.getByTestId('preview').evaluate(n => {
      n.style.backgroundImage = 'repeating-linear-gradient(90deg, black 0 1px, white 1px 3px)';
      n.animate({ backgroundPositionX: ['0px', '30px'] }, { duration: 1000, iterations: Infinity });
    });
    const field = page.getByRole('textbox');
    expect(await page.getByTestId('preview').evaluate(n => getComputedStyle(n).backdropFilter)).toBe('blur(4px)');
    for (let i = 0; i < 2; i++) {
      await open.click();
      expect(await dialog.evaluate(n => {
        const part = getComputedStyle(n, '::backdrop');
        return [n.matches(':modal'), part.backgroundColor, part.backdropFilter,
          getComputedStyle(n).filter, getComputedStyle(n).backdropFilter];
      })).toEqual([true, 'rgba(51, 51, 51, 0.5)', 'blur(6px)', 'none', 'none']);
      await open.evaluate(n => n.focus());
      expect(await field.evaluate(n => document.activeElement === n)).toBe(true);
      await page.keyboard.press('Escape');
      await dialog.waitFor({ state: 'hidden' });
      expect(await open.evaluate(n => document.activeElement === n)).toBe(true);
    }
  });
  const invalid = [
    source.replace('dialog id="library"', 'view id="library"'),
    source.replace('#33333380', '#333333;opacity:0'),
    ...['blur(-1px)', 'blur(10000px)', 'url(/filter)'].map(value => source.replace('blur(6px)', value)),
  ];
  for (const [i, bad] of invalid.entries()) {
    const { result } = build('invalid-backdrop-' + i, bad, false);
    expect(result.exitCode).toBe(1);
    expect(result.stdout.toString()).toContain('::backdrop');
  }
});

const comparisons = page => page.evaluate(() => {
  const host = [...document.querySelectorAll('*')].find(node => node.turnWork);
  return host.turnWork.maxima ?? 0;
});
function settled(page, id, value) {
  return fixtureReady(page, id, `document.querySelector('[data-testid=${id}]')?.textContent===${JSON.stringify(value)}`);
}

test('keyboard records work on capture without commands and preserve scalar keyup', async () => {
  const html = publish('key-capture', `component App:
  state down = ""
  state up = ""
  action record(key: string, e: KeyboardEvent):
    down = e.code
  action release(key: string):
    up = key
  view:
    column keycapture=record:
      input aria-label="Field" keyup=release
      text down testId="down"
      text up testId="up"
`, false);
  await visit(html, async (page, url) => {
    await page.goto(url.href);
    await page.getByRole('textbox').press('a');
    expect(await read(page, 'down')).toBe('KeyA');
    expect(await read(page, 'up')).toBe('a');
  });
});

test('keyboard records preserve native defaults except for handled shortcuts', async () => {
  const html = publish('shortcuts', `component App:
  state last = ""
  state count = 0
  action shortcut(key: string, e: KeyboardEvent):
    if !e.isComposing:
      last = key + e.key + e.code
      if e.ctrlKey || e.metaKey:
        preventDefault()
        stopPropagation()
        if e.shiftKey:
          count = count + 10
      elif e.repeat && e.altKey:
        count = count + 1
  action click:
    count = count + 1
  view:
    column:
      view tabindex=0 keydown=shortcut testId="canvas":
        text "Canvas"
      input aria-label="Edit"
      button "Apply" press=click
      text last testId="last"
      text count.toString() testId="count"
`, false);
  await visit(html, async (page, url) => {
    await page.goto(url.href);
    const canvas = page.getByTestId('canvas');
    const key = options => canvas.evaluate((node, options) => {
      let heard = false;
      const listen = () => { heard = true; };
      document.addEventListener('keydown', listen);
      const e = new KeyboardEvent('keydown', { bubbles: true, cancelable: true, ...options });
      node.dispatchEvent(e);
      document.removeEventListener('keydown', listen);
      return [e.defaultPrevented, heard];
    }, options);
    expect(await key({ key: 'z', code: 'KeyZ', ctrlKey: true, shiftKey: true })).toEqual([true, false]);
    expect(await read(page, 'last')).toBe('zzKeyZ');
    expect(await key({ key: 'Enter', isComposing: true, metaKey: true })).toEqual([false, true]);
    expect(await read(page, 'last')).toBe('zzKeyZ');
    expect(await key({ key: 'ArrowRight', repeat: true, altKey: true })).toEqual([false, true]);
    expect(await read(page, 'count')).toBe('11');
    await page.getByRole('textbox').press('z');
    expect(await page.getByRole('textbox').inputValue()).toBe('z');
    await page.getByRole('button').press('Space');
    expect(await read(page, 'count')).toBe('12');
  });
});

test('numeric styles reject unknown units and keep the last valid width', async () => {
  const source = `component App:
  state size = 100
  action invalid:
    size = -1
  action overflow:
    size = size / 0
  action recover:
    size = 125
  view:
    column:
      button "Invalid" press=invalid
      button "Overflow" press=overflow
      button "Recover" press=recover
      view width=size testId="box"
`;
  const { result } = build('bad-unit', source.replace('width=size', 'display="grid" grid-template-columns=\`\${size}qu 1fr\`'), false);
  expect(result.exitCode).toBe(1);
  expect(result.stdout.toString() + result.stderr.toString()).toContain('grid-template-columns needs numeric slots');
  await visit(publish('numeric-domain', source, false), async (page, url) => {
    await page.goto(url.href);
    const width = () => page.getByTestId('box').evaluate(n => n.style.width);
    for (const label of ['Invalid', 'Overflow']) {
      await page.getByText(label).click();
      expect(await width()).toBe('100px');
    }
    await page.getByText('Recover').click();
    expect(await width()).toBe('125px');
  });
});

test('numeric styles project a shared transform and keyed resource values', async () => {
  const { result, out } = build('graph', `type Point = { x: number }
component App:
  resource points = load() as shape Point[] else empty()
  view:
    column translate="10px 2px":
      for item, i in points key=i:
        column translate=\`\${item.x}px 2px\` scale=0.5 flex-grow=item.x testId="point":
          svg width=10 height=10:
            rect width=10 height=10
          button "Node"
`, false, { 'app.ts': 'export function load() { return [{ x: 0.5 }, { x: 20.25 }]; }' });
  expect(result.exitCode, result.stdout.toString() + result.stderr.toString()).toBe(0);
  await visit(readFileSync(join(out, 'index.html'), 'utf8'), async (page, url) => {
    await page.goto(url.href);
    const point = page.getByTestId('point').last();
    await point.waitFor({state: 'attached'});
    expect(await point.evaluate(n => [n.style.translate, getComputedStyle(n).scale, n.style.flexGrow, getComputedStyle(n.parentElement).translate]))
      .toEqual(['20.25px 2px', '0.5', '20.25', '10px 2px']);
  }, path => path.endsWith('.mjs') ? new Response(Bun.file(join(out, path))) : undefined);
});

test('numeric styles keep keyed controls mounted across fractional positions', async () => {
  const html = publish('numeric', `component App:
  state x = -8.5
  state size = 100
  state zoom = 1
  action step:
    x = x + 0.5
    size = size + 1
    zoom = 0.75
  view:
    column:
      button "Step" press=step
      column position="relative" width=size scale=zoom translate=\`\${x}px 2px\` testId="graph":
        for item, i in range(2) key=i:
          button "Node" position="absolute" left=x flex-grow=zoom testId="node"
      view display="grid" grid-template-columns=\`\${size}px 1fr\` testId="grid"
`, false);
  await visit(html, async (page, url) => {
    await page.goto(url.href);
    const node = await page.getByTestId('node').last().elementHandle();
    expect(await node.evaluate(n => n.style.left)).toBe('-8.5px');
    await page.getByText('Step').evaluate(n => {
      for (let i = 0; i < 20; i++) n.click();
    });
    expect(await node.evaluate(n => [n.isConnected, n.style.left, n.style.flexGrow])).toEqual([true, '1.5px', '0.75']);
    expect(await page.getByTestId('graph').evaluate(n => [n.style.width, n.style.scale, n.style.translate]))
      .toEqual(['120px', '0.75', '1.5px 2px']);
    expect(await page.getByTestId('grid').evaluate(n => n.style.gridTemplateColumns)).toBe('120px 1fr');
  });
});

test('keyed swatches accept only six hexadecimal digits after the hash', async () => {
  const { result, out } = build('swatches', `type Item = { color: string }
component App:
  resource points = load() as shape Item[] else empty()
  state chosen = "#112233"
  action edit(value: string):
    chosen = value
  view:
    column:
      input aria-label="Color" value=chosen input=edit
      for item, i in points key=i:
        view background-color=(i == 0 ? chosen : item.color) testId="swatch":
          text "Node"
`, false, { 'app.ts': 'export function load() { return [{color:"#112233"}, {color:"#13aAbB"}]; }' });
  expect(result.exitCode, result.stdout.toString() + result.stderr.toString()).toBe(0);
  await visit(readFileSync(join(out, 'index.html'), 'utf8'), async (page, url) => {
    await page.goto(url.href);
    const rows = page.getByTestId('swatch');
    await rows.nth(1).waitFor();
    const colors = () => rows.evaluateAll(nodes => nodes.map(n => getComputedStyle(n).backgroundColor));
    const field = page.getByRole('textbox');
    for (let red = 0; red < 20; red++) {
      await field.fill('#' + red.toString(16).padStart(2, '0') + 'aBcD');
      expect(await colors()).toEqual([`rgb(${red}, 171, 205)`, 'rgb(19, 170, 187)']);
    }
    for (const invalid of ['#abc', '#000000;opacity:0', 'url(/image)', '#12345g']) {
      await field.fill(invalid);
      expect(await colors()).toEqual(['rgb(19, 171, 205)', 'rgb(19, 170, 187)']);
      expect(await rows.first().getAttribute('style')).not.toContain(invalid);
    }
    await field.fill('#FFFFFF');
    expect(await colors()).toEqual(['rgb(255, 255, 255)', 'rgb(19, 170, 187)']);
  }, path => path.endsWith('.mjs') ? new Response(Bun.file(join(out, path))) : undefined);
});

const rowsOnly = readFileSync(new URL('./fixtures/list-maximum-reply.contract', import.meta.url), 'utf8');

test('element geometry resolves the pressed row without a resize handler', async () => {
  const html = publish('geometry-rows', `component App:
  state width = 0
  action read:
    width = frame("pane").width
  view:
    column:
      text width.toString() testId="width"
      for item, i in range(2) key=i:
        column id="pane" width=(i == 0 ? 80 : 160):
          button "Read" press=read
`, false);
  await visit(html, async (page, url) => {
    await page.goto(url.href);
    await page.getByText('Read').last().click();
    expect(await read(page, 'width')).toBe('160');
    await page.getByText('Read').first().click();
    expect(await read(page, 'width')).toBe('80');
  });
});

test('element geometry tracks border boxes, transformed frames and natural height', async () => {
  const html = publish('geometry', readFileSync(new URL('./fixtures/geometry.contract', import.meta.url), 'utf8'), false);
  await visit(html, async (page, url) => {
    await page.goto(url.href);
    await settled(page, 'size', '120x40');
    await page.getByText('Read').click();
    expect(await read(page, 'bounds')).toBe('60/80');
    await page.getByText('Grow').click();
    await settled(page, 'size', '240x40');
    await page.getByText('Read').click();
    expect(await read(page, 'bounds')).toBe('120/96');
    expect(await page.locator('#pane').evaluate(n => n.offsetHeight)).toBe(40);
    await page.getByText('Hide').click();
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    expect(await read(page, 'samples')).toBe('2');
  });
});

test('scroll commands see newly mounted cards and leave visible cards in place', async () => {
  const html = publish('reveal', `component App:
  state count = 3
  action reveal:
    count = 6
    scrollIntoView("card-4", block="nearest")
  view:
    column:
      button "Reveal" press=reveal
      scroll height=80 testId="list":
        for item, i in range(count) key=i:
          view id=\`card-\${i}\` height=40 min-height=40:
            text "Card"
`, false);
  await visit(html, async (page, url) => {
    await page.goto(url.href);
    const button = page.getByRole('button');
    const list = page.getByTestId('list');
    await button.click();
    expect(await list.evaluate(n => n.scrollTop)).toBe(120);
    await list.evaluate(n => { n.scrollTop = 140; });
    await button.click();
    expect(await list.evaluate(n => [n.scrollTop, window.scrollY])).toEqual([140, 0]);
  });
});

test('scroll offsets apply after resizing and preserve user movement on unchanged axes', async () => {
  const html = publish('offsets', `component App:
  state x = 12
  state y = 21
  state wide = false
  state edits = 0
  state observed = 0
  action moved(left: number, top: number):
    observed = left
  action zoom:
    wide = true
    x = 300
  action edit:
    edits = edits + 1
  action reset:
    y = 0
  view:
    column:
      button "Zoom" press=zoom
      button "Edit" press=edit
      button "Reset" press=reset
      text edits.toString()
      text observed.toString() testId="observed"
      scroll width=100 height=80 scrollLeft=x scrollTop=y scroll=moved testId="track":
        view width=(wide ? 360 : 160) height=240 min-height=240
`, false);
  await visit(html, async (page, url) => {
    await page.goto(url.href);
    const track = page.getByTestId('track');
    const offsets = () => track.evaluate(n => [n.scrollLeft, n.scrollTop]);
    expect(await offsets()).toEqual([12, 21]);
    await track.evaluate(n => { n.scrollTop = 50; });
    await page.getByText('Zoom').click();
    expect(await offsets()).toEqual([260, 50]);
    await track.evaluate(n => { n.scrollLeft = 67; });
    await settled(page, 'observed', '67');
    await page.getByText('Edit').click();
    expect(await offsets()).toEqual([67, 50]);
    await page.getByText('Reset').click();
    expect(await offsets()).toEqual([67, 0]);
  });
});

test('captured pointers stay on the pressed row and finish once', async () => {
  const html = publish('pointer-rows', readFileSync(new URL('./fixtures/pointer-rows.contract', import.meta.url), 'utf8'), false);
  await visit(html, async (page, url) => {
    await page.goto(url.href);
    const row = page.getByRole('button').last();
    const node = await row.elementHandle();
    const { x, y } = await row.boundingBox();
    const border = await row.evaluate(n => n.clientLeft);
    await page.mouse.move(x + border + 10, y + 20);
    expect(await read(page, 'sample')).toBe('mouse/0/10');
    await page.mouse.down();
    await page.keyboard.down('Shift');
    await page.mouse.move(x + border + 130, y + 20);
    await page.keyboard.up('Shift');
    await node.evaluate(n => n.dispatchEvent(new PointerEvent('pointermove', { pointerId: 23 })));
    expect(await read(page, 'sample')).toBe('mouse/1/130/shift');
    await page.mouse.move(x + 10, y + 20);
    await page.mouse.up();
    expect(await read(page, 'counts')).toBe('1/1/0');
    await row.click();
    expect(await read(page, 'counts')).toBe('2/2/1');
    await page.mouse.down();
    await node.evaluate(n => n.releasePointerCapture(1));
    await page.mouse.move(x + 18, y + 20);
    await page.mouse.up();
    expect(await read(page, 'counts')).toBe('3/3/1');
    await row.press('Space');
    expect(await read(page, 'counts')).toBe('3/3/2');
    await page.mouse.down();
    await node.evaluate(n => n.dispatchEvent(new PointerEvent('pointercancel', { pointerId: 1 })));
    await page.mouse.up();
    expect(await read(page, 'counts')).toBe('4/4/2');
    await page.mouse.down();
    await page.getByText('Remove').evaluate(n => n.click());
    await page.mouse.up();
    expect(await node.evaluate(n => n.isConnected)).toBe(false);
    await row.click();
    expect(await read(page, 'counts')).toBe('6/5/3');
  });
});

function replaceOne(html, anchor, replacement) {
  expect(html.split(anchor)).toHaveLength(2);
  return html.replace(anchor, replacement);
}

test('control paint follows press, placeholder and keyboard focus', async () => {
  const html = publish('control-paint', `component App:
  view:
    column:
      button "Save" background-color="#ffffff":
        :active:
          background-color="#333333"
      view tabindex=0 testId="item" background-color="#ffffff":
        :hover:
          background-color="#abcdef"
        :focus-visible:
          background-color="#123456"
        text "Item"
      input aria-label="Field" placeholder="Search" color="#111111":
        ::placeholder:
          color="#333333"
      button "Disabled" disabled=true background-color="#ffffff":
        :active:
          background-color="#333333"
`, false);
  await visit(html, async (page, url) => {
    await page.goto(url.href);
    const save = page.getByRole('button', { name: 'Save' });
    const item = page.getByTestId('item');
    const field = page.getByRole('textbox');
    const background = node => node.evaluate(n => getComputedStyle(n).backgroundColor);
    await save.hover();
    await page.mouse.down();
    expect(await background(save)).toBe('rgb(51, 51, 51)');
    await page.mouse.up();
    expect(await background(save)).toBe('rgb(255, 255, 255)');
    const bounds = await item.boundingBox();
    await item.hover();
    expect(await background(item)).toBe('rgb(171, 205, 239)');
    await save.focus();
    await page.keyboard.press('Tab');
    expect(await background(item)).toBe('rgb(18, 52, 86)');
    expect(await item.boundingBox()).toEqual(bounds);
    await page.keyboard.press('Tab');
    expect(await background(item)).toBe('rgb(171, 205, 239)');
    expect(await field.evaluate(n => getComputedStyle(n, '::placeholder').color)).toBe('rgb(51, 51, 51)');
    await field.fill('Query');
    expect(await field.evaluate(n => getComputedStyle(n).color)).toBe('rgb(17, 17, 17)');
    const disabled = page.getByRole('button', { name: 'Disabled' });
    await disabled.hover();
    await page.mouse.down();
    expect(await background(disabled)).toBe('rgb(255, 255, 255)');
    await page.mouse.up();
  });
});

test('the cold scalar carrier admits a fitting list and refuses an oversized write', async () => {
  const out = join(work, 'cold-scalar.html');
  const fixture = Bun.spawnSync(['cargo', 'test', '-p', 'exact-static-web', '--lib',
    'publish_a_cold_scalar_bounded_list'], {
    cwd: root, env: {...process.env, CARGO_INCREMENTAL: '0', EXACT_COLD_SCALAR_LIST: out},
  });
  expect(fixture.exitCode, fixture.stdout.toString() + fixture.stderr.toString()).toBe(0);
  await visit(readFileSync(out, 'utf8'), async (page, url) => {
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.goto(url.href);
    expect(errors).toEqual([]);
    expect(await read(page, 'tags')).toBe('initial');
    await page.getByTestId('save').click();
    expect(await read(page, 'tags')).toBe('a,b');
    await page.getByTestId('refuse').click();
    expect(await read(page, 'tags')).toBe('a,b');
  });
}, 120000);

for (const dev of [false, true]) {
  const mode = dev ? 'development' : 'release';
  test(`${mode} reply-only refusal has the declared shape failure`, async () => {
    const html = publish(`${mode}-reply-only-message`, rowsOnly, dev);
    await visit(html, async (page, url) => {
      if (dev) {
        await page.addInitScript(() => {
          window.replyErrors = [];
          window.Error = new Proxy(Error, {
            apply(target, receiver, args) {
              const error = Reflect.apply(target, receiver, args);
              window.replyErrors.push(error.message);
              return error;
            },
          });
        });
      }
      await page.route('https://bounds.example/rows', route => route.fulfill({
        json: [{ id: 1 }, { id: 2 }, { id: 3 }],
      }));
      await page.goto(url.href);
      await settled(page, 'resource', 'shape');
      expect(await read(page, 'rows')).toBe('0');
      if (dev) {
        expect(await page.evaluate(() => window.replyErrors))
          .toContain('rows: list length 3 exceeds the declared maximum 2');
      }
    });
  });
  test(`${mode} names the unavailable bounded app-data carrier`, () => {
    const fixture = join(root, 'apps/web-fixture/data');
    const module = readFileSync(join(fixture, 'app.ts'), 'utf8');
    const app = readFileSync(join(fixture, 'app.contract'), 'utf8')
      .replace('as shape number', 'as shape number[2]').replace('${answer}', '${answer.length}');
    const { result, out } = build(`${mode}-app-data`, app, dev, { 'app.ts': module });
    expect(result.exitCode).toBe(1);
    const { findings } = JSON.parse(result.stdout);
    expect(findings.some(({ message }) => message.includes('the resource must answer a number')
      && message.includes('list `answer` declares a maximum of 2')
      && message.includes('no enforcing carrier')), JSON.stringify(findings)).toBe(true);
    expect(existsSync(out)).toBe(false);
  });

  test(`${mode} persisted root lists hydrate only within their declared maximum`, async () => {
    const source = once(state, '= ["initial"]', '= ["initial"] persist');
    const html = publish(`${mode}-persisted`, source, dev);
    await visit(html, async (page, url) => {
      const ready = () => fixtureReady(page, 'capture', "!!document.querySelector('[data-testid=capture]')?.onclick");
      await page.goto(new URL('?tags=a,b', url).href);
      await ready();
      await page.getByTestId('capture').click();
      const key = await page.evaluate(() => Object.keys(localStorage).find(k => k.endsWith(':tags')));
      expect(key).toBeTruthy();
      await page.reload();
      await ready();
      expect(await read(page, 'tags')).toBe('a,b');
      await page.evaluate(k => localStorage.setItem(k, JSON.stringify(['a', 'b', 'c'])), key);
      await page.reload();
      await ready();
      expect(await read(page, 'tags')).toBe('initial');
    });
  });

  test.skipIf(!process.env.EXACT_WEB_BAKE)(`${mode} Rust app data admits only fitting baked lists`, async () => {
    const fixture = join(root, 'apps/web-fixture/data');
    const source = readFileSync(join(fixture, 'app.contract'), 'utf8')
      .replace('as shape number', 'as shape number[2]').replace('${answer}', '${answer.length}');
    const inputs = {
      'app.json': readFileSync(join(fixture, 'app.rust.json')),
      'rust/Cargo.toml': readFileSync(join(fixture, 'rust/Cargo.toml'), 'utf8').replaceAll('../../../../', root + '/'),
      'rust/src/lib.rs': `use exact_data_seam::{DataError, DataSource, Value};
struct Rows;
impl DataSource for Rows {
    fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {
        match source {
            "countLetters" => {
                let text = args[0].as_str().ok_or_else(|| DataError::BadArguments("expected text".into()))?;
                Ok(Value::list(vec![Value::Number(1.0); text.len()]))
            }
            other => Err(DataError::UnknownSource(other.into())),
        }
    }
}
exact_logic_abi::export!(Rows, Rows);
`,
    };
    const fits = build(`${mode}-rust-data-fitting`, source.replace('aaaaaabc', 'ab'), dev, inputs);
    expect(fits.result.exitCode, fits.result.stdout.toString() + fits.result.stderr.toString()).toBe(0);
    await visit(readFileSync(join(fits.out, 'answer/index.html'), 'utf8'), async (page, url) => {
      await page.goto(new URL('answer', url).href);
      expect(await read(page, 'data-answer')).toBe('2');
    });
    const overlong = build(`${mode}-rust-data-overlong`, source.replace('aaaaaabc', 'abc'), dev, inputs);
    expect(overlong.result.exitCode).toBe(1);
    const { findings } = JSON.parse(overlong.result.stdout);
    expect(findings.some(({ id, message }) => id === 'web.rust-bake-type'
      && message.includes('list: list length 3 exceeds the declared maximum 2')), JSON.stringify(findings)).toBe(true);
    expect(existsSync(overlong.out)).toBe(false);

    const pending = source.replace('component App:\n',
      'component App:\n  state query = "ab"\n  action change:\n    query = "abc"\n')
      .replace('countLetters("aaaaaabc")', 'countLetters(query)')
      .replace('    main:\n', '    main:\n      button press=change:\n        text "Change"\n');
    const called = build(`${mode}-rust-data-called`, pending, dev, inputs);
    expect(called.result.exitCode).toBe(1);
    const refusal = JSON.parse(called.result.stdout).findings;
    expect(refusal.some(({ id, message }) => id === 'web.rust-bake-carrier'
      && message.includes('list `answer` declares a maximum of 2')
      && message.includes('no enforcing carrier')), JSON.stringify(refusal)).toBe(true);
    expect(existsSync(called.out)).toBe(false);
  }, 240000);
  const oversizedReply = (entry, count) => async () => {
    // The release resource-only publication has its own decoder and delivery path.
    const source = entry === 'resource' ? rowsOnly : replies;
    let calls = 0;
    const html = origin => publish(`${mode}-${entry}`,
      entry === 'resource' ? source.replace('https://bounds.example', origin) : source, dev);
    const resourceAnswer = () => Response.json(Array.from({ length: count }, (_, id) => ({ id })));
    await visit(html, async (page, url) => {
      if (entry === 'mutation') await page.route('https://bounds.example/**', async route => {
        const resource = route.request().url().endsWith('/rows');
        if (resource) {
          await route.fulfill({ json: Array.from({ length: count }, (_, id) => ({ id })) });
        } else {
          calls++;
          if (calls === 3) await route.abort('aborted');
          else await route.fulfill({ json: calls === 1 ? [1, 2] : [1, 2, 3] });
        }
      });
      await page.goto(url.href);
      if (entry === 'mutation') {
        await settled(page, 'rows', '2');
        const before = dev ? await comparisons(page) : 0;
        await page.getByTestId('save').click();
        await settled(page, 'saved', '2');
        if (dev) expect(await comparisons(page) - before).toBe(1);
        await page.getByTestId('save').click();
      }
      await fixtureReady(page, 'reply reached the DOM', entry === 'resource'
        ? "document.querySelector('[data-testid=rows]')?.textContent==='3'||document.querySelector('[data-testid=resource]')?.textContent==='shape'"
        : `document.querySelector('[data-testid=pending]')?.textContent==='false'`);
      expect(await read(page, entry)).toBe('shape');
      expect(await read(page, entry === 'resource' ? 'rows' : 'saved')).toBe(entry === 'resource' ? '0' : '2');
      expect(calls).toBe(entry === 'resource' ? 1 : 2);
      if (entry === 'mutation') {
        expect(await read(page, 'mutation-message')).toContain('saved: list length 3 exceeds the declared maximum 2');
        const before = dev ? await comparisons(page) : 0;
        await page.getByTestId('save').click();
        await settled(page, 'mutation', 'offline');
        expect(await read(page, 'saved')).toBe('2');
        expect(calls).toBe(3);
        if (dev) expect(await comparisons(page) - before).toBe(0);
      } else if (dev) {
        expect(await comparisons(page)).toBe(1);
      }
    }, path => {
      if (path === '/rows') {
        calls++;
        return resourceAnswer();
      }
    });
  };
  test(`${mode} resource refuses oversized replies`, oversizedReply('resource', 3), 30000);
  test(`${mode} mutation refuses oversized replies`, oversizedReply('mutation', 2), 30000);

  const stateMaximum = operation => async () => {
    const source = operation === 'typed write'
      ? state.slice(state.indexOf('component App:')).replace(
        /  action submit:[\s\S]*?  action capture:/,
        '  state input = "a,b,c"\n  action capture:',
      ).replace(/      input .*\n/, '').replace('searchParam(top(nav), "tags")', 'input')
      : operation === 'visit restore' ? ownedVisit(state) : state;
    const html = publish(`${mode}-${operation.replace(' ', '-')}`, source, dev);
    await visit(html, async (page, url) => {
      const errors = [];
      page.on('pageerror', error => errors.push(error.message));
      const ready = () => fixtureReady(page, 'capture', "!!document.querySelector('[data-testid=capture]')?.onclick");
      if (operation !== 'visit restore') {
        await page.goto(new URL('?tags=a,b,c', url).href);
        await ready();
        const before = dev ? await comparisons(page) : 0;
        await page.getByTestId('capture').click();
        expect(await read(page, 'before')).toBe('initial');
        expect(await read(page, 'tags')).toBe('initial');
        if (dev) expect(await comparisons(page) - before).toBe(1);
        if (operation === 'typed write') {
          if (dev) {
            const verdict = await page.evaluate(() =>
              [...document.querySelectorAll('*')].find(node => node.turnWork).exact.verdict);
            expect(verdict).toBe('CommitRefused');
          }
          expect(errors).toEqual([]);
          return;
        }
      }
      await page.goto(new URL('?tags=a,b', url).href);
      await ready();
      const before = dev ? await comparisons(page) : 0;
      await page.getByTestId('capture').click();
      expect(await read(page, 'before')).toBe('changed');
      expect(await read(page, 'tags')).toBe('a,b');
      if (dev) expect(await comparisons(page) - before).toBe(1);
      if (operation === 'search split') return;
      await page.reload();
      await ready();
      expect(await read(page, 'tags')).toBe('a,b');
      if (dev) expect(await comparisons(page)).toBe(2);
      await page.evaluate(() => {
        const entry = navigation.currentEntry.getState();
        const row = entry.kept[entry.router.stack.at(-1)[0]];
        const slot = row.findIndex(value => Array.isArray(value) && value.join(',') === 'a,b');
        if (slot < 0) throw Error('The accepted list was absent from the real visit record');
        row[slot] = ['a', 'b', 'c'];
        navigation.updateCurrentEntry({ state: entry });
      });
      await page.reload();
      await ready();
      expect(await read(page, 'tags')).toBe('initial');
      expect(await read(page, 'before')).toBe('changed');
      if (dev) expect(await comparisons(page)).toBe(2);
      expect(await read(page, 'literal')).toBe('restore(saved.slots); visitRecord() function array(v)');
      expect(errors).toEqual([]);
    });
  };
  test(`${mode} search split enforces the state maximum`, stateMaximum('search split'), 30000);
  test(`${mode} visit restore enforces the state maximum`, stateMaximum('visit restore'), 30000);
  test(`${mode} typed write enforces the state maximum`, stateMaximum('typed write'), 30000);

  test(`${mode} restores nested maxima in the browser visit state`, async () => {
    const source = state.replace('  state tags:', '  state batches: string[2][] = [["initial"]]\n  state tags:')
      .replace('    before = "changed"', '    before = "changed"\n    batches = batches')
      .replace('      text before testId="before"', '      text before testId="before"\n      text batches.length.toString() testId="batches"');
    const html = publish(`${mode}-nested-visit`, ownedVisit(source), dev);
    const exercise = (document, seeded = false) => visit(document, async (page, url) => {
      await page.goto(new URL('?tags=a,b', url).href);
      const ready = () => fixtureReady(page, 'restore nested state',
        "!!document.querySelector('[data-testid=capture]')?.onclick");
      await ready();
      await page.getByTestId('capture').click();
      const restore = async (count, overflow) => {
        await page.evaluate(({ count, overflow }) => {
          const entry = navigation.currentEntry.getState();
          const row = entry.kept[entry.router.stack.at(-1)[0]];
          const slot = row.findIndex(value => Array.isArray(value) && Array.isArray(value[0]));
          if (slot < 0) throw Error('The nested list was absent from the real visit record');
          row[slot] = Array.from({ length: count }, () => ['accepted']);
          if (overflow) row[slot][count - 1].push('other', 'extra');
          navigation.updateCurrentEntry({ state: entry });
        }, { count, overflow });
        const start = performance.now();
        await page.reload();
        await ready();
        expect(await read(page, 'batches')).toBe(overflow ? '1' : String(count));
        expect(await read(page, 'before')).toBe('changed');
        if (dev) {
          const total = await comparisons(page);
          console.info(`nested visit: ${count} items, ${total} comparisons including boot, ${(performance.now() - start).toFixed(1)} ms`);
          return total;
        }
      };
      if (seeded) return restore(64, true);
      const small = await restore(8, false);
      const large = await restore(64, false);
      if (dev) expect(large - small).toBe(56);
      await restore(64, true);
    });
    await exercise(html);
    const missingBound = once(html, 'keptBounds(row.slice())', 'row');
    await expect(exercise(missingBound, true)).rejects.toThrow('Received: "64"');
  }, 30000);

  test(`${mode} typed write work follows the plan with tabs and scrollers`, async () => {
    for (const tabs of [false, true]) for (const scroller of [false, true]) for (const bounded of [false, true]) {
      let source = state;
      if (tabs) source = source.replace('  home "/"', '  tab home "/"\n  tab other "/other"');
      if (scroller) source = source.replace('    column:\n', '    scroll height=60 overflow-y="auto" testId="scroll":\n');
      if (!bounded) source = source.replace('string[2]', 'string[]');
      const html = publish(`${mode}-selection-${+tabs}${+scroller}${+bounded}`, source, dev);
      await visit(html, async (page, url) => {
        await page.goto(new URL('?tags=a,b,c', url).href);
        const cold = await page.evaluate(text => new DOMParser().parseFromString(text, 'text/html')
          .querySelector('[data-testid=tags]').textContent, html);
        expect(cold).toBe('initial');
        await fixtureReady(page, 'selected write', "!!document.querySelector('[data-testid=capture]')?.onclick");
        expect(await read(page, 'tags')).toBe(cold);
        expect(await page.getByTestId('scroll').count()).toBe(Number(scroller));
        const before = dev ? await comparisons(page) : 0;
        await page.getByTestId('capture').click();
        expect(await read(page, 'tags')).toBe(bounded ? 'initial' : 'a,b,c');
        if (dev) expect(await comparisons(page) - before).toBe(Number(bounded));
      });
    }
  }, 30000);

  test(`${mode} nested reply checks each reached maximum once`, async () => {
    const source = rowsOnly.replace('id: number', 'ids: number[64]').replaceAll('Row[2]', 'Row[]');
    const html = publish(`${mode}-nested`, source, dev);
    async function observe(product, lists, items) {
      let result, attempts = 0;
      const start = performance.now();
      await visit(product, async (page, url) => {
        await page.route('https://bounds.example/rows', async route => {
          attempts++;
          await route.fulfill({ json: Array.from({ length: lists }, (_, i) => ({
            ids: Array.from({ length: items }, (_, j) => i + j),
          })) });
        });
        await page.goto(url.href);
        await fixtureReady(page, 'nested reply', `document.querySelector('[data-testid=rows]')?.textContent==='${lists}'||document.querySelector('[data-testid=resource]')?.textContent==='shape'`);
        result = [await read(page, 'resource'), await read(page, 'rows')];
        if (dev) result.push(await comparisons(page));
      });
      if (dev) console.info(`nested reply: ${lists} lists of ${items}, ${result[2]} comparisons, ${(performance.now() - start).toFixed(1)} ms`);
      expect(attempts).toBe(1);
      return result;
    }
    const check = (result, lists) => {
      const outcome = lists === 0 ? ['shape', '0'] : ['ok', String(lists)];
      expect(result).toEqual(dev ? [...outcome, lists || 1] : outcome);
    };
    for (const lists of [1, 64]) for (const items of [8, 64])
      check(await observe(html, lists, items), lists);
    check(await observe(html, 1, 65), 0);
    const relaxed = replaceOne(html, 'if(v.length>n)', 'if(v.length>n+1)');
    const acceptedTooMany = await observe(relaxed, 1, 65);
    expect(acceptedTooMany).toEqual(dev ? ['ok', '1', 1] : ['ok', '1']);
    expect(() => check(acceptedTooMany, 0)).toThrow();
    if (dev) {
      const count = '$work.maxima=($work.maxima||0)+1;';
      const repeated = replaceOne(html, count, count + "if(v.length>n)throw Error('seeded list limit');" + count);
      const repeatedWork = await observe(repeated, 64, 8);
      expect(repeatedWork).toEqual(['ok', '64', 128]);
      expect(() => check(repeatedWork, 64)).toThrow();
    }
  }, 30000);
}

const savedRows = `type Batch = { values: number[2] }
source load() -> DESTINATION:
  url "https://bounds.example/rows"
component App:
  resource rows = load() as shape DESTINATION else empty()
  state saved: DESTINATION = []
  action save:
    saved = rows
  view:
    column:
      text rows.length.toString() testId="rows"
      text saved.length.toString() testId="saved"
      button press=save testId="save":
        text "Save"
`;

for (const dev of [false, true]) {
  const mode = dev ? 'development' : 'release';
  test(`${mode} writing admitted reply rows adds zero item visits`, async () => {
    const inspect = async (html, items, bounded) => {
      let result;
      let requests = 0;
      const instrument = origin => {
        const page = html(origin);
        if (!dev) return page;
        return replaceOne(page, 'return {value:row.decode(parsed)};',
          "return {value:new Proxy(row.decode(parsed),{get(list,key){if(globalThis.countItems&&typeof key==='string'&&/^[0-9]+$/.test(key))globalThis.itemVisits++;return Reflect.get(list,key)}})};");
      };
      await visit(instrument, async (page, url) => {
        await page.goto(url.href);
        await settled(page, 'rows', String(items));
        if (dev) {
          result = await page.evaluate(() => {
            globalThis.itemVisits = 0;
            globalThis.countItems = true;
            const work = [...document.querySelectorAll('*')].find(node => node.turnWork).turnWork;
            const before = work.maxima ?? 0;
            const start = performance.now();
            try { document.querySelector('[data-testid=save]').click(); }
            finally { globalThis.countItems = false; }
            return {
              visits: globalThis.itemVisits,
              comparisons: (work.maxima ?? 0) - before,
              ms: performance.now() - start,
            };
          });
        } else {
          await page.getByTestId('save').click();
        }
        expect(await read(page, 'saved')).toBe(String(items));
      }, path => {
        if (path !== '/rows') return;
        requests++;
        return Response.json(Array.from({ length: items }, (_, i) => ({ values: [i, i + 1] })));
      });
      expect(requests).toBe(1);
      if (dev) console.info(`admitted write, ${bounded ? 'bounded' : 'open'} destination: ${items} rows, ${result.visits} item visits, ${result.comparisons} comparisons, ${result.ms.toFixed(3)} ms`);
      return result;
    };

    const accepts = ({ visits, comparisons }, bounded) => {
      if (visits !== 0) throw Error(`typed write visited ${visits} admitted rows`);
      expect(comparisons).toBe(Number(bounded));
    };
    for (const bounded of [false, true]) for (const items of [8, 64]) {
      const app = savedRows.replaceAll('DESTINATION', bounded ? 'Batch[64]' : 'Batch[]');
      const fixture = (suffix, transform = html => html) => origin => transform(
        publish(`${mode}-saved-rows-${+bounded}-${items}${suffix}`, app.replace('https://bounds.example', origin), dev),
      );
      const work = await inspect(fixture(''), items, bounded);
      if (dev) {
        accepts(work, bounded);
        const seeded = await inspect(fixture('-repeat', html => replaceOne(html,
          'function write(i,v){edits.push([i,v]);}',
          'function write(i,v){v.forEach(item=>$max(item[0],2,"saved[].values"));edits.push([i,v]);}',
        )), items, bounded);
        expect(() => accepts(seeded, bounded)).toThrow(`typed write visited ${items} admitted rows`);
      }
    }
  }, 30000);
}
