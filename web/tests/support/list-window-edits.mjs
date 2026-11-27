import { expect, test } from 'bun:test';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { suiteBrowser } from '../../../tools/browser/launch.mjs';
import { once, rejectionMessage } from './differential.mjs';

const list = (windowed, rows, body, port = 160) => `
      list virtualized=${windowed}${windowed ? ' estimated-item-height=96' : ''} appearance="none" height=${port} overflow-y="auto" testId="list"
        for row in ${rows} key=row
          column height=96
${body}`;
const members = (head, size) => JSON.stringify([
  ...head, ...Array.from({ length:size - 3 }, (_, index) => `tail-${index}`),
]);

export const edits = {
  blur: windowed => `component App
  state locked = false
  state count = 0
  action lock
    locked = true
  action blurred
    count = count + 1
  view
    column
      text \`\${count}\` testId="accepted"${list(windowed, '[0]', `            button press=lock blur=blurred disabled=locked testId="row-button"
              text "Lock"
            text \`\${count}\` testId="row-count"`)}
`,
  draft: windowed => `component App
  state count = 0
  action advance
    count = count + 1
  view
    column
      button press=advance testId="advance"
        text "Advance"
      text \`\${count}\` testId="accepted"${list(windowed, '[0]', `            input readonly=false value=(count < 2 ? "A" : "B") aria-label="Draft" testId="draft"`)}
`,
  focus: windowed => `component App
  state rows = ["A", "B"]
  action reorder
    rows = ["B", "A"]
  view
    column${list(windowed, 'rows', `            button press=reorder testId=\`button-\${row}\`
              text row`)}
`,
  nested: (windowed, edit = '') => `component App
  state draft = "A"
  action reset
    draft = "B"
  action typeDraft(value: string)
    draft = value
  view
    column
      button press=reset testId="advance"
        text "Reset"${list(windowed, '[0]', `            list virtualized=false appearance="none"
              for child in [0] key=child
                input value=draft${edit} aria-label="Draft" testId="draft"`)}
`,
  membership: (windowed, size = 3) => `component App
  state items = ${members(['a', 'b', 'c'], size)}
  action remove
    items = ${members(['b', 'c'], size)}
  action swap
    items = ${members(['c', 'b'], size)}
  view
    column
      button press=remove testId="remove"
        text "Remove"
      button press=swap testId="swap"
        text "Swap"${list(windowed, 'items', '            text row testId="item"', 96)}
`,
  literal: windowed => `component App
  state unrelated = 0
  action count
    unrelated = unrelated + 1
  view
    column
      button press=count testId="count"
        text \`\${unrelated}\`${list(windowed, '[0, 1]', '            text "x" testId="item"', 96)}
`,
};

const nextPaint = page => page.evaluate(() => new Promise(resolve =>
  requestAnimationFrame(() => requestAnimationFrame(resolve))));

export async function observeEdit({ cli, engine }, kind, mode, source, change = html => html, synchronous = false) {
  const work = mkdtempSync(join(tmpdir(), 'list-edit-'));
  const app = join(work, 'app');
  const out = join(work, 'out');
  let browser, server;
  try {
    mkdirSync(app);
    writeFileSync(join(app, 'app.json'), '{"name":"List Edit","app":{"id":"dev.exact.web.list-edit","name":"List Edit"}}');
    writeFileSync(join(app, 'app.contract'), source);
    const args = [cli, '--static-web', 'build', app, '--out', out, '--json'];
    if (mode === 'development') args.push('--dev');
    const built = Bun.spawnSync(args);
    expect(built.exitCode, String(built.stdout) + String(built.stderr)).toBe(0);
    const live = change(await Bun.file(join(out, 'index.html')).text());
    const cold = live.replace(/<script\b[^>]*>[\s\S]*?<\/script>/g, '');
    server = Bun.serve({ port:0, fetch: request => new Response(
      new URL(request.url).pathname === '/cold' ? cold : live,
      { headers:{'content-type':'text/html'} }) });
    browser = await suiteBrowser(engine);
    const page = await browser.newPage({ viewport:{ width:420, height:240 } });
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.goto(server.url.href);
    await nextPaint(page);
    let result;
    if (kind === 'blur') {
      const button = page.getByTestId('row-button');
      await button.evaluate((node, synchronous) => {
        const read = id => document.querySelector(`[data-testid=${id}]`).textContent;
        if (synchronous) {
          const set = node.setAttribute.bind(node);
          node.setAttribute = (name, value) => {
            if (name === 'disabled') node.blur();
            set(name, value);
          };
        }
        node.addEventListener('click', () => { window.clickEnd = [read('accepted'), read('row-count')]; });
      }, synchronous);
      await button.press('Space');
      await nextPaint(page);
      result = { end:await page.evaluate(() => window.clickEnd), settled:await page.getByTestId('row-count').textContent() };
    } else if (kind === 'focus') {
      const focused = page.getByTestId('button-B');
      await focused.press('Space');
      await nextPaint(page);
      result = await page.getByTestId('list').evaluate(node => ({
        order:[...node.querySelectorAll('button')].map(button => button.textContent),
        focus:document.activeElement.dataset.testid ?? null,
      }));
    } else if (kind === 'literal') {
      await page.getByTestId('count').click();
      result = { rows:await page.getByTestId('item').allTextContents(), count:await page.getByTestId('count').textContent() };
    } else if (kind === 'membership') {
      const read = await page.getByTestId('list').evaluateHandle(list => () => {
        const top = list.getBoundingClientRect().top;
        const lead = [...list.querySelectorAll('[data-testid=item]')].find(item => {
          const bounds = item.closest('[aria-posinset]')?.getBoundingClientRect() ?? item.parentElement.getBoundingClientRect();
          return bounds.top <= top + 1 && bounds.bottom > top + 1;
        })?.textContent ?? null;
        return { lead, work:window.windowMembershipChecks === undefined ? null : {
          scans:list.windowRowWork.discovered, checks:window.windowMembershipChecks,
          mounted:list.querySelectorAll('[aria-posinset]').length,
        } };
      });
      const start = performance.now();
      const snapshots = await page.evaluate(read => [null, 'remove', 'swap'].map(id => {
        if (id) document.querySelector(`[data-testid=${id}]`).click();
        return read();
      }), read);
      await nextPaint(page);
      const settled = await page.evaluate(read => read(), read);
      result = { task:snapshots.map(value => value.lead), settled:settled.lead };
      if (settled.work) {
        result.work = [...snapshots.map(value => value.work), settled.work];
        console.info(JSON.stringify({ membership:result.work, elapsedMs:performance.now() - start }));
      }
    } else {
      const draft = page.getByTestId('draft');
      const read = () => draft.evaluate(node => [node.value, node.selectionStart, node.readOnly]);
      const advance = () => page.getByTestId('advance').evaluate(button => button.click());
      await draft.focus();
      await draft.evaluate(node => node.setSelectionRange(node.value.length, node.value.length));
      await draft.press('g');
      if (kind === 'draft') {
        await advance();
        await nextPaint(page);
        const equal = await read();
        await advance();
        await nextPaint(page);
        result = { equal, changed:await read() };
      } else {
        result = { live:await read() };
        await page.goto(new URL('/cold', server.url).href);
        result.cold = await draft.evaluate(node => [node.value, node.readOnly]);
      }
    }
    expect(errors).toEqual([]);
    return result;
  } finally {
    await browser?.close();
    server?.stop(true);
    rmSync(work, { recursive:true, force:true });
  }
}

export function registerWindowEdits(options) {
  for (const mode of ['release', 'development']) {
    if (options.engine === 'chromium') {
      test(`${mode} native disabling and awaited synchronous blur`, async () => {
        const trusted = await observeEdit(options, 'blur', mode, edits.blur(true));
        expect(trusted.end[1]).toBe(trusted.end[0]);
        expect(trusted.settled).toBe('1');
        const nested = await observeEdit(options, 'blur', mode, edits.blur(true), undefined, true);
        expect(nested).toEqual({ end:['1', '0'], settled:'0' });
      });
      test(`${mode} reordered surviving rows settle in order, with focus awaited`, async () => {
        expect(await observeEdit(options, 'focus', mode, edits.focus(true)))
          .toEqual({ order:['B', 'A'], focus:null });
      });
    }
    test(`${mode} window keeps a draft when its bound value stays equal`, async () => {
      const check = async change => {
        const { equal, changed } = await observeEdit(options, 'draft', mode, edits.draft(true), change);
        expect(equal, 'an equal bound value preserves the draft and caret').toEqual(['Ag', 2, false]);
        expect(changed[0]).toBe('B');
      };
      await check();
      expect(await rejectionMessage(check(html => once(html,
        'changed=!row.windowDraft||model!==(node.model??node.defaultValue)', 'changed=true'))))
        .toMatch('an equal bound value preserves the draft and caret');
    });
    test(`${mode} unread text in a nested list takes the window default`, async () => {
      const check = async change => {
        const { live, cold } = await observeEdit(options, 'nested', mode, edits.nested(true), change);
        expect(live[0], 'the unread field refuses a native edit').toBe('A');
        expect(live[2]).toBe(true);
        expect(cold).toEqual(['A', true]);
      };
      await check();
      for (const edit of [' readonly=false', ' input=typeDraft', ' change=typeDraft']) {
        const { live, cold } = await observeEdit(options, 'nested', mode, edits.nested(true, edit));
        expect(live[2], edit).toBe(false);
        expect(cold).toEqual(['A', false]);
      }
      expect(await rejectionMessage(check(html => once(html, '</body>', `<script>
document.querySelector('[data-testid=draft]').readOnly=false;
</script></body>`)))).toMatch('the unread field refuses a native edit');
    });
    test(`${mode} window publishes the leading key in each accepted task`, async () => {
      const check = async change => {
        expect(await observeEdit(options, 'membership', mode, edits.membership(true), change),
          'the leading key follows both accepted tasks before the frame')
          .toEqual({ task:['a','b','c'], settled:'c' });
      };
      await check();
      const defer = html => once(html, 'if(changed[0]<before.length&&state.slots.size)windowPatchBand', 'if(false)windowPatchBand');
      expect(await rejectionMessage(check(defer))).toMatch('the leading key follows both accepted tasks before the frame');
    });
    test(`${mode} literal window rows omit the content patch helper`, async () => {
      const check = async (change = html => html) => {
        const result = await observeEdit(options, 'literal', mode, edits.literal(true), html => {
          html = change(html);
          expect(html).toContain('function windowRows(');
          expect(html, 'literal window rows omit the content patch helper').not.toContain('windowPatchItem');
          return html;
        });
        expect(result).toEqual({ rows:['x', 'x'], count:'1' });
      };
      await check();
      expect(await rejectionMessage(check(html => once(html, 'function windowRows(', 'function windowPatchItem(){}function windowRows('))))
        .toMatch('literal window rows omit the content patch helper');
    });
  }
  test('window membership work follows one scan and two bounded mounted passes', async () => {
    const instrument = html => once(html, 'function windowPatchItem(slot,row){', anchor =>
      `${anchor}window.windowMembershipChecks=(window.windowMembershipChecks??0)+1;`);
    const check = async (size, seed = html => html) => {
      const { task, settled, work:[before, removed, swapped, frame] } = await observeEdit(
        options, 'membership', 'development', edits.membership(true, size), html => seed(instrument(html)));
      expect({task,settled}).toEqual({task:['a','b','c'],settled:'c'});
      expect(removed.scans - before.scans).toBe(size - 1);
      expect(swapped.scans - removed.scans).toBe(size - 1);
      expect(frame.scans - swapped.scans).toBe(0);
      expect(removed.checks - before.checks, 'removal checks each mounted slot at most once').toBeLessThanOrEqual(before.mounted);
      expect(swapped.checks - removed.checks).toBeLessThanOrEqual(removed.mounted);
      expect(frame.checks - swapped.checks).toBeLessThanOrEqual(frame.mounted);
    };
    for (const size of [8,64]) await check(size);
    const replay = html => once(html, 'const {rail,slots,first,end,observer}=state;', anchor =>
      `${anchor}for(const slot of slots.values())windowPatchItem(slot,slot._windowItem);`);
    expect(await rejectionMessage(check(64, replay))).toMatch('removal checks each mounted slot at most once');
  });
}
