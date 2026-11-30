import {afterAll, beforeAll, expect, test} from 'bun:test';
import {mkdirSync, mkdtempSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {suiteBrowser} from '../../../tools/browser/launch.mjs';
import {tool} from '../../../tools/browser/paths.mjs';
import awaited from './awaited.json';
import {dialogStaging} from './dialog-staging.mjs';
import {interceptPublication} from '../caltrain-home/support.mjs';

const root = resolve(import.meta.dir, '../../..');
const modes = ['release', 'development'];
const failures = ['failure-local', 'failure-late', 'failure-kept', 'failure-keyed', 'failure-refresh', 'failure-viewport'];
const fixtures = ['interaction', 'route', 'delivery', 'scalar-delivery', 'handoff',
  'dialog-cache', 'dialog-rows', 'dialog-order', 'dialog-clock', ...failures];
const sites = new Map();
const caseIds = new Set();
let browser, temp;

beforeAll(async () => {
  expect(Object.keys(awaited).filter(id => !caseIds.has(id))).toEqual([]);
  temp = mkdtempSync(join(tmpdir(), 'exact-commit-windows-'));
  const publisher = process.env.EXACT_COMMIT_WINDOWS_PUBLISHER ||
    tool(root, 'exact', ['-p', 'exact-cli', '--bin', 'exact']);
  const drawing = Bun.spawn(['cargo', 'test', '-q', '-p', 'exact-static-web', '--test',
    'commit-window-drawing', '--', '--ignored'], {
    cwd: root, env: {...process.env, CARGO_INCREMENTAL: '0', EXACT_COMMIT_WINDOWS_DRAWING: join(temp, 'drawing')},
    stdout: 'inherit', stderr: 'inherit',
  });
  expect(await drawing.exited).toBe(0);
  for (const fixture of [...fixtures, 'drawing']) for (const mode of modes) {
    const out = join(temp, fixture, mode);
    if (fixture !== 'drawing') {
      mkdirSync(join(temp, fixture), {recursive: true});
      const args = ['--static-web', 'build', join(import.meta.dir, fixture), '--out', out];
      if (mode === 'development') args.push('--dev');
      const built = Bun.spawnSync([publisher, ...args], {cwd: root});
      expect(built.exitCode, built.stdout.toString() + built.stderr.toString()).toBe(0);
    }
    const site = Bun.serve({hostname: '127.0.0.1', port: 0, async fetch(request) {
      const path = new URL(request.url).pathname;
      const file = Bun.file(join(out, path.endsWith('/') ? path + 'index.html' :
        path.includes('.') ? path : path + '/index.html'));
      if (!await file.exists()) return new Response(null, {status: 404});
      if (!failures.includes(fixture) || !path.endsWith('/')) return new Response(file);
      const plain = await file.text(), seed = new URL(request.url).searchParams.get('seed');
      const html = seed === 'native' ? plain : failureProbe(plain, fixture, mode, seed);
      return new Response(html, {headers: {'content-type': 'text/html'}});
    }});
    sites.set(fixture + '/' + mode, site);
  }
  browser = await suiteBrowser();
}, 120000);

afterAll(async () => {
  try { await browser?.close(); }
  finally {
    for (const site of sites.values()) site.stop(true);
    if (temp) rmSync(temp, {recursive: true, force: true});
  }
});

function observe() {
  const by = id => document.querySelector('[data-testid="' + id + '"]');
  const faults = [], errors = [];
  addEventListener('error', event => errors.push(event.error?.name ?? event.message));
  addEventListener('unhandledrejection', event => errors.push(event.reason?.name ?? String(event.reason)));
  const press = id => {
    const button = by(id);
    if (!button?.onclick) throw Error('Missing activated button ' + id);
    button.click();
    return document.body.exact?.verdict ?? null;
  };
  let field, pane;
  const snapshot = () => {
    const input = by('draft'), scroll = by('pane');
    const nav = navigation.currentEntry;
    return {
      draftNode: input === field && field?.isConnected,
      paneNode: scroll === pane && pane?.isConnected,
      value: input?.value ?? null,
      selection: input ? [input.selectionStart, input.selectionEnd, input.selectionDirection] : null,
      focus: document.activeElement === field,
      scroll: scroll ? [scroll.scrollLeft, scroll.scrollTop, window.scrollX, window.scrollY] : null,
      inert: !!input?.closest('[inert]'),
      address: location.pathname + location.search + location.hash,
      history: [history.length, nav.key, nav.index,
        navigation.entries().map(entry => [entry.url, entry.getState() ?? null])],
      storage: [Object.entries(sessionStorage), Object.entries(localStorage), document.cookie],
      count: by('count')?.textContent,
      route: by('address')?.textContent ?? null,
      detail: by('detail')?.textContent ?? null,
      pending: by('pending')?.textContent ?? null,
      failed: by('failed')?.textContent ?? null,
      last: by('last')?.textContent ?? null,
      extra: !!by('extra'),
    };
  };
  globalThis.probe = {
    by, press, faults, errors, snapshot,
    onCountWrite(change) {
      const node = by('count').firstChild;
      const {get, set} = Object.getOwnPropertyDescriptor(CharacterData.prototype, 'data');
      Object.defineProperty(node, 'data', {
        configurable: true, get,
        set(value) {
          delete node.data;
          change();
          set.call(node, value);
        },
      });
    },
    remember() {
      field = by('draft'); pane = by('pane');
      field.setSelectionRange(1, 5, 'backward');
      pane.scrollTop = 37;
      return snapshot();
    },
  };
}

async function draft(page) {
  await page.getByTestId('draft').focus();
  await page.keyboard.insertText('typed draft');
  const before = await page.evaluate(() => probe.remember());
  expect(before).toMatchObject({
    draftNode: true, paneNode: true, focus: true, value: 'typed draft',
    selection: [1, 5, 'backward'], scroll: [0, 37, 0, 0],
  });
  return before;
}

const settled = page => page.evaluate(() => new Promise(resolve =>
  requestAnimationFrame(() => requestAnimationFrame(resolve))));
const press = (page, id) => page.evaluate(id => probe.press(id), id);
function developmentVerdict(mode, observed, expected) {
  if (mode === 'development') expect(observed).toBe(expected);
}

function expectFields(failures, entry = []) {
  if (Array.isArray(entry)) expect(failures).toEqual(entry);
  else expect(failures.filter(field => !Object.hasOwn(entry.either, field))).toEqual(entry.required);
}

test('awaited fields reject a newly passing case or a different change', () => {
  const entry = awaited['handoff install stamp/release'];
  expectFields(['history'], entry);
  expectFields(['focus', 'history'], entry);
  for (const failures of [[], ['focus'], ['focus', 'history', 'value']]) {
    expect(() => expectFields(failures, entry)).toThrow('expect(received).toEqual(expected)');
  }
});

function add(name, fixture, run, selectedModes = modes, seed) {
  for (const mode of selectedModes) {
    const id = name + '/' + mode;
    caseIds.add(id);
    test((awaited[id] ? 'awaited: ' : '') + id, async () => {
      const page = await browser.newPage();
      try {
        await page.addInitScript(observe);
        const url = sites.get(fixture + '/' + mode).url.href;
        if (seed) await interceptPublication(page, url, seed.from, seed.to);
        const {before, after, extra = {}, detail = {}} = await run(page, url, mode);
        const failures = Object.keys(before).filter(key =>
          JSON.stringify(before[key]) !== JSON.stringify(after[key]));
        for (const [key, agrees] of Object.entries(extra)) if (!agrees) failures.push(key);
        failures.sort();
        console.info('COMMIT_WINDOW ' + id + ' ' + JSON.stringify({failures, ...detail}));
        expectFields(failures, seed?.failures ??
          (process.env.EXACT_WEB_COMMIT_WINDOWS_STRICT === '1' ? [] : awaited[id]));
      } finally {
        await page.context().close();
      }
    }, 20000);
  }
}

function todo(name, fixture, run) {
  test.todo(name, async () => {
    for (const mode of modes) {
      const page = await browser.newPage();
      try {
        await page.addInitScript(observe);
        await run(page, sites.get(fixture + '/' + mode).url.href, mode);
      } finally {
        await page.context().close();
      }
    }
  });
}

dialogStaging(add, todo);

async function ready(page, url) {
  await page.goto(url);
  await page.waitForFunction(() => !!probe.by('advance')?.onclick);
}

async function recover(page, before) {
  const verdict = await press(page, 'advance');
  await settled(page);
  const after = await page.evaluate(() => probe.snapshot());
  return {verdict, count: after.count, fromSavedCount: after.count === String(Number(before.count) + 1)};
}

async function showPopover(page) {
  await page.evaluate(() => {
    const dialog = probe.by('dialog');
    dialog.setAttribute('popover', 'manual');
    dialog.showPopover();
    if (!dialog.matches(':popover-open') || dialog.open) throw Error('Expected a live nonmodal popover');
    const native = dialog.showModal;
    dialog.showModal = function () {
      try { return native.call(this); }
      catch (error) { probe.faults.push(error.name); throw error; }
    };
  });
}

add('preparation refusal control', 'interaction', async (page, url, mode) => {
  await ready(page, url);
  const before = await draft(page);
  const verdict = await press(page, 'invalid');
  developmentVerdict(mode, verdict, 'CommitRefused');
  const after = await page.evaluate(() => probe.snapshot());
  const recovery = await recover(page, before);
  return {before, after, extra: {recovery: recovery.fromSavedCount}, detail: {verdict, recovery}};
});

add('releaseDialogs', 'interaction', async (page, url, mode) => {
  await ready(page, url);
  await showPopover(page);
  const before = await draft(page);
  const verdict = await press(page, 'reveal');
  developmentVerdict(mode, verdict, 'CommitRefused');
  expect(await page.evaluate(() => probe.faults)).toEqual(['InvalidStateError']);
  const after = await page.evaluate(() => probe.snapshot());
  const recovery = await recover(page, before);
  return {before, after, extra: {recovery: recovery.fromSavedCount}, detail: {verdict, recovery}};
});

add('two-command dialog rollback', 'interaction', async (page, url, mode) => {
  await ready(page, url);
  await page.evaluate(() => {
    const second = probe.by('dialog2');
    second.setAttribute('popover', 'manual');
    second.showPopover();
    if (!second.matches(':popover-open') || second.open) throw Error('Expected second dialog as live nonmodal popover');
    const native = second.showModal;
    second.showModal = function () {
      try { return native.call(this); }
      catch (error) { probe.faults.push(error.name); throw error; }
    };
  });
  const before = await draft(page);
  const verdict = await press(page, 'reveal-two');
  developmentVerdict(mode, verdict, 'CommitRefused');
  expect(await page.evaluate(() => probe.faults)).toEqual(['InvalidStateError']);
  const firstOpen = await page.evaluate(() => probe.by('dialog').open);
  expect(firstOpen).toBe(false);
  const after = await page.evaluate(() => probe.snapshot());
  const recovery1 = await recover(page, before);
  const verdict2 = await press(page, 'advance');
  await settled(page);
  const after2 = await page.evaluate(() => probe.snapshot());
  const recovery2 = after2.count === String(Number(before.count) + 2);
  return {
    before,
    after,
    extra: {
      firstDialogClosed: !firstOpen,
      recovery1: recovery1.fromSavedCount,
      recovery2,
    },
    detail: {verdict, verdict2, firstOpen, recovery1, count2: after2.count},
  };
});

add('releaseDialogs open then throw', 'interaction', async (page, url, mode) => {
  await ready(page, url);
  const before = await draft(page);
  await page.evaluate(() => {
    const pop = document.createElement('div');
    pop.setAttribute('popover', 'auto');
    pop.setAttribute('data-testid', 'auto-popover');
    document.body.append(pop);
    pop.showPopover();
    if (!pop.matches(':popover-open')) throw Error('Expected open auto popover');
    const dialog = probe.by('dialog');
    const orig = dialog.showModal.bind(dialog);
    dialog.showModal = function () {
      orig();
      probe.popoverDismissedByModal = !pop.matches(':popover-open');
      const err = new DOMException('opened then threw', 'InvalidStateError');
      probe.faults.push(err.name);
      throw err;
    };
  });
  const verdict = await press(page, 'reveal');
  developmentVerdict(mode, verdict, 'CommitRefused');
  expect(await page.evaluate(() => probe.faults)).toEqual(['InvalidStateError']);
  expect(await page.evaluate(() => ({
    dialogOpen: probe.by('dialog').open,
    dismissed: probe.popoverDismissedByModal,
    popoverRestored: probe.by('auto-popover').matches(':popover-open'),
  }))).toEqual({dialogOpen: false, dismissed: true, popoverRestored: true});
  const after = await page.evaluate(() => probe.snapshot());
  const recovery = await recover(page, before);
  return {before, after, extra: {recovery: recovery.fromSavedCount}, detail: {verdict, recovery}};
});

add('releaseDialogs post-commit autofocus reconcile', 'interaction', async (page, url, mode) => {
  await ready(page, url);
  const before = await draft(page);
  // Simulate an inert autofocus subtree preceding a disabled autofocus control that becomes
  // enabled synchronously during commitView() right after showModal().
  await page.evaluate(() => {
    const dialog = probe.by('dialog');
    const inertWrap = document.createElement('div');
    inertWrap.setAttribute('inert', '');
    const inertAuto = document.createElement('input');
    inertAuto.setAttribute('autofocus', '');
    inertWrap.append(inertAuto);
    inertWrap.remove = () => {};
    dialog.append(inertWrap);
    const input = document.createElement('input');
    input.setAttribute('autofocus', '');
    input.setAttribute('data-testid', 'dialog-autofocus');
    input.disabled = true;
    input.remove = () => {};
    dialog.append(input);
    probe.onCountWrite(() => { input.disabled = false; });
    const origShowModal = dialog.showModal.bind(dialog);
    dialog.showModal = function () {
      origShowModal();
      // During showModal(), input is still disabled so it cannot be focused yet.
      probe.beforeCommitFocused = document.activeElement === input;
    };
  });
  const verdict = await press(page, 'reveal');
  developmentVerdict(mode, verdict, 'Accepted');
  await settled(page);
  const state = await page.evaluate(() => ({
    open: probe.by('dialog').open,
    beforeCommitFocused: probe.beforeCommitFocused,
    afterCommitFocused: document.activeElement === probe.by('dialog-autofocus'),
  }));
  expect(state).toEqual({open: true, beforeCommitFocused: false, afterCommitFocused: true});
  const after = await page.evaluate(() => ({...probe.snapshot(), count: probe.by('count').textContent}));
  const expected = {
    ...before,
    draftNode: false,
    paneNode: false,
    value: null,
    selection: null,
    focus: false,
    scroll: null,
    count: '1',
  };
  const recovery = await recover(page, expected);
  return {before: expected, after, extra: {recovery: recovery.fromSavedCount}, detail: {verdict, state, recovery}};
});

add('releaseDialogs inert autofocus falls back to visible button', 'interaction', async (page, url, mode) => {
  await ready(page, url);
  const before = await draft(page);
  await page.evaluate(() => {
    const dialog = probe.by('dialog');
    // Non-focusable [autofocus] element + inert [autofocus] subtree both precede a real button.
    const nonFocus = document.createElement('div');
    nonFocus.setAttribute('autofocus', '');
    nonFocus.remove = () => {};
    dialog.append(nonFocus);
    const inertWrap = document.createElement('div');
    inertWrap.setAttribute('inert', '');
    const inertAuto = document.createElement('input');
    inertAuto.setAttribute('autofocus', '');
    inertWrap.append(inertAuto);
    inertWrap.remove = () => {};
    dialog.append(inertWrap);
    const btn = document.createElement('button');
    btn.setAttribute('data-testid', 'dialog-fallback-btn');
    btn.disabled = true;
    btn.remove = () => {};
    dialog.append(btn);
    probe.onCountWrite(() => { btn.disabled = false; });
  });
  const verdict = await press(page, 'reveal');
  developmentVerdict(mode, verdict, 'Accepted');
  await settled(page);
  const state = await page.evaluate(() => ({
    open: probe.by('dialog').open,
    focusedFallback: document.activeElement === probe.by('dialog-fallback-btn'),
  }));
  expect(state).toEqual({open: true, focusedFallback: true});
  const after = await page.evaluate(() => ({...probe.snapshot(), count: probe.by('count').textContent}));
  const expected = {
    ...before,
    draftNode: false,
    paneNode: false,
    value: null,
    selection: null,
    focus: false,
    scroll: null,
    count: '1',
  };
  const recovery = await recover(page, expected);
  return {before: expected, after, extra: {recovery: recovery.fromSavedCount}, detail: {verdict, state, recovery}};
});

add('releaseDialogs autofocus dialog keeps self focus over ordinary buttons', 'interaction', async (page, url, mode) => {
  await ready(page, url);
  const before = await draft(page);
  await page.evaluate(() => {
    const dialog = probe.by('dialog');
    dialog.setAttribute('autofocus', '');
    dialog.setAttribute('tabindex', '-1');
    // Keep synthetic autofocus/tabindex across commitView() attribute sync on this fixture dialog.
    dialog.removeAttribute = () => {};
    // Both a descendant [autofocus] and an ordinary button are present; dialog's own autofocus wins.
    const childAuto = document.createElement('input');
    childAuto.dataset.k = 'synth-auto';
    childAuto.setAttribute('autofocus', '');
    childAuto.remove = () => {};
    const btn = document.createElement('button');
    btn.dataset.k = 'synth-btn';
    btn.textContent = 'Dismiss';
    btn.disabled = true;
    btn.remove = () => {
      btn.disabled = false;
    };
    dialog.append(childAuto, btn);
  });
  const verdict = await press(page, 'reveal');
  developmentVerdict(mode, verdict, 'Accepted');
  await settled(page);
  const state = await page.evaluate(() => ({
    open: probe.by('dialog').open,
    focusedDialog: document.activeElement === probe.by('dialog'),
  }));
  expect(state).toEqual({open: true, focusedDialog: true});
  const after = await page.evaluate(() => ({...probe.snapshot(), count: probe.by('count').textContent}));
  const expected = {
    ...before,
    draftNode: false,
    paneNode: false,
    value: null,
    selection: null,
    focus: false,
    scroll: null,
    count: '1',
  };
  const recovery = await recover(page, expected);
  return {before: expected, after, extra: {recovery: recovery.fromSavedCount}, detail: {verdict, state, recovery}};
});

add('releaseDialogs nonmodal open dialog refuses showModal and stays open', 'interaction', async (page, url, mode) => {
  await ready(page, url);
  await page.evaluate(() => {
    const dialog = probe.by('dialog');
    dialog.show();
    if (!dialog.open || dialog.matches(':modal')) throw Error('Expected open non-modal dialog');
    const orig = dialog.showModal.bind(dialog);
    dialog.showModal = function () {
      try { return orig(); }
      catch (err) { probe.faults.push(err.name); throw err; }
    };
  });
  const before = await draft(page);
  const verdict = await press(page, 'reveal');
  developmentVerdict(mode, verdict, 'CommitRefused');
  expect(await page.evaluate(() => probe.faults)).toEqual(['InvalidStateError']);
  expect(await page.evaluate(() => ({
    open: probe.by('dialog').open,
    modal: probe.by('dialog').matches(':modal'),
  }))).toEqual({open: true, modal: false});
  const after = await page.evaluate(() => probe.snapshot());
  const recovery = await recover(page, before);
  return {before, after, extra: {recovery: recovery.fromSavedCount}, detail: {verdict, recovery}};
});

add('releaseDialogs skips negative tabindex button during sequential focus', 'interaction', async (page, url, mode) => {
  await ready(page, url);
  const before = await draft(page);
  await page.evaluate(() => {
    const dialog = probe.by('dialog');
    const neg = document.createElement('button');
    neg.dataset.k = 'synth-neg';
    neg.setAttribute('tabindex', '-1');
    neg.remove = () => {};
    const ok = document.createElement('button');
    ok.dataset.k = 'synth-ok';
    ok.setAttribute('data-testid', 'dialog-seq-ok');
    ok.disabled = true;
    ok.remove = () => {};
    dialog.append(neg, ok);
    probe.onCountWrite(() => { ok.disabled = false; });
  });
  const verdict = await press(page, 'reveal');
  developmentVerdict(mode, verdict, 'Accepted');
  await settled(page);
  const state = await page.evaluate(() => ({
    open: probe.by('dialog').open,
    focusedSeqOk: document.activeElement === probe.by('dialog-seq-ok'),
  }));
  expect(state).toEqual({open: true, focusedSeqOk: true});
  const after = await page.evaluate(() => ({...probe.snapshot(), count: probe.by('count').textContent}));
  const expected = {
    ...before,
    draftNode: false,
    paneNode: false,
    value: null,
    selection: null,
    focus: false,
    scroll: null,
    count: '1',
  };
  const recovery = await recover(page, expected);
  return {before: expected, after, extra: {recovery: recovery.fromSavedCount}, detail: {verdict, state, recovery}};
});

add('releaseDialogs re-entrant focus commit', 'interaction', async (page, url, mode) => {
  await ready(page, url);
  const before = await draft(page);
  const {verdict, nested} = await page.evaluate(() => {
    const dialog = probe.by('dialog');
    dialog.tabIndex = -1;
    const nested = [];
    dialog.addEventListener('focus', () => {
      const count = probe.by('count').textContent;
      const v = probe.press('advance');
      nested.push([count, probe.by('count').textContent, v]);
    }, {once: true});
    const verdict = probe.press('reveal');
    return {verdict, nested};
  });
  expect(nested).toHaveLength(1);
  developmentVerdict(mode, verdict, 'Accepted');
  await settled(page);
  expect(await page.evaluate(() => probe.by('dialog').open)).toBe(true);
  // Outer reveal incremented count (0 -> 1) and hid editor; deferred advance incremented count (1 -> 2).
  expect(await page.evaluate(() => probe.by('count').textContent)).toBe('2');
  expect(await page.evaluate(() => probe.by('draft'))).toBeNull();
  const after = await page.evaluate(() => ({...probe.snapshot(), count: probe.by('count').textContent}));
  const expected = {
    ...before,
    draftNode: false,
    paneNode: false,
    value: null,
    selection: null,
    focus: false,
    scroll: null,
    count: '2',
  };
  const recovery = await recover(page, expected);
  return {
    before: expected,
    after,
    extra: {recovery: recovery.fromSavedCount, synchronousWrite: nested[0][0] === nested[0][1]},
    detail: {verdict, nested, recovery},
  };
});

add('releaseDialogs re-entrant focus throw', 'interaction', async (page, url, mode) => {
  await ready(page, url);
  const before = await draft(page);
  const {verdict, nested} = await page.evaluate(() => {
    const dialog = probe.by('dialog');
    dialog.tabIndex = -1;
    const nested = [];
    dialog.addEventListener('focus', () => {
      const count = probe.by('count').textContent;
      const v = probe.press('advance');
      nested.push([count, probe.by('count').textContent, v]);
    }, {once: true});
    const orig = dialog.showModal.bind(dialog);
    dialog.showModal = function () {
      orig();
      const err = new DOMException('opened then threw', 'InvalidStateError');
      probe.faults.push(err.name);
      throw err;
    };
    const verdict = probe.press('reveal');
    return {verdict, nested};
  });
  expect(nested).toHaveLength(1);
  developmentVerdict(mode, verdict, 'CommitRefused');
  expect(await page.evaluate(() => probe.faults)).toEqual(['InvalidStateError']);
  await settled(page);
  expect(await page.evaluate(() => probe.by('dialog').open)).toBe(false);
  // The refused reveal discards the advance it staged when the dialog took focus.
  const after = await page.evaluate(() => probe.snapshot());
  const recovery = await recover(page, before);
  return {
    before,
    after,
    extra: {recovery: recovery.fromSavedCount, synchronousWrite: nested[0][0] === nested[0][1]},
    detail: {verdict, nested, recovery},
  };
});

add('releaseDialogs modal open then patch throw restores auto popover', 'interaction', async (page, url, mode) => {
  await ready(page, url);
  const before = await draft(page);
  await page.evaluate(() => {
    // Two sibling auto popovers where p2 is opened via an invoker inside p1 (DOM order reversed: p2 before p1).
    const p2 = document.createElement('div');
    p2.id = 'sibling-pop-2';
    p2.setAttribute('popover', 'auto');
    p2.setAttribute('data-testid', 'auto-popover-patch-2');
    p2.remove = () => {};
    const p1 = document.createElement('div');
    p1.id = 'sibling-pop-1';
    p1.setAttribute('popover', 'auto');
    p1.setAttribute('data-testid', 'auto-popover-patch');
    p1.remove = () => {};
    const trig = document.createElement('button');
    trig.setAttribute('popovertarget', 'sibling-pop-2');
    p1.append(trig);
    document.body.append(p2, p1);
    p1.showPopover();
    p2.showPopover({source: trig});
    if (!p1.matches(':popover-open') || !p2.matches(':popover-open')) {
      throw Error('Expected nested sibling auto popovers open');
    }
    const dialog = probe.by('dialog');
    const origShowModal = dialog.showModal.bind(dialog);
    dialog.showModal = function () {
      origShowModal();
      probe.popoverDismissedByModal = !p1.matches(':popover-open') && !p2.matches(':popover-open');
      probe.onCountWrite(() => {
        const err = new DOMException('patch failed after showModal', 'InvalidStateError');
        probe.faults.push(err.name);
        throw err;
      });
    };
  });
  const verdict = await press(page, 'reveal');
  developmentVerdict(mode, verdict, 'CommitRefused');
  expect(await page.evaluate(() => probe.faults)).toEqual(['InvalidStateError']);
  expect(await page.evaluate(() => ({
    dialogOpen: probe.by('dialog').open,
    dismissed: probe.popoverDismissedByModal,
    popover1Restored: probe.by('auto-popover-patch').matches(':popover-open'),
    popover2Restored: probe.by('auto-popover-patch-2').matches(':popover-open'),
  }))).toEqual({dialogOpen: false, dismissed: true, popover1Restored: true, popover2Restored: true});
  const after = await page.evaluate(() => probe.snapshot());
  const recovery = await recover(page, before);
  return {before, after, extra: {recovery: recovery.fromSavedCount}, detail: {verdict, recovery}};
});

async function detachedPopoverRollback(page, url, mode) {
  await ready(page, url);
  const before = await draft(page);
  const {verdict, trace} = await page.evaluate(() => {
    const pane = probe.by('pane');
    // Real auto popover inside `pane` with NO `remove()` override; `reveal` sets
    // `editor = false` so `patch()` genuinely detaches `pane` and `pop` from DOM.
    const pop = document.createElement('div');
    pop.id = 'detached-auto-pop';
    pop.setAttribute('popover', 'auto');
    pop.setAttribute('data-testid', 'detached-auto-pop');
    pane.append(pop);
    pop.showPopover();
    if (!pop.matches(':popover-open')) throw Error('Expected popover open before reveal');

    const trace = {};
    const origRemove = Element.prototype.remove;
    let savedParent = null, savedNext = null;
    Element.prototype.remove = function () {
      if (this === pane) {
        Element.prototype.remove = origRemove;
        savedParent = pane.parentNode;
        savedNext = pane.nextSibling;
        // Perform the real removal so `pop.isConnected` becomes false.
        origRemove.call(pane);
        trace.disconnectedDuringPatch = !pane.isConnected && !pop.isConnected;
        // Hook `forced.clear()` inside `catch` (strictly after `turn.rollback` and
        // strictly before `finally { turn.abort }`) to simulate synchronous DOM rollback.
        const origClear = Set.prototype.clear;
        Set.prototype.clear = function () {
          Set.prototype.clear = origClear;
          const res = origClear.call(this);
          trace.dialogClosedBeforeDomRollback = !probe.by('dialog').open;
          trace.popoverStillClosedBeforeDomRollback = !pop.matches(':popover-open');
          // Try an action while rollback restores the dialog and popover.
          const countBefore = probe.by('count').textContent;
          probe.press('advance');
          trace.reentryDeferredDuringRollback = probe.by('count').textContent === countBefore;
          savedParent.insertBefore(pane, savedNext);
          trace.reconnectedInDomRollback = pane.isConnected && pop.isConnected;
          return res;
        };
        const err = new DOMException('patch threw after detaching popover subtree', 'InvalidStateError');
        probe.faults.push(err.name);
        throw err;
      }
      return origRemove.call(this);
    };
    const verdict = probe.press('reveal');
    trace.dialogOpenAfter = probe.by('dialog').open;
    trace.popoverConnectedAfter = pop.isConnected;
    trace.popoverOpenAfter = pop.matches(':popover-open');
    return {verdict, trace};
  });
  developmentVerdict(mode, verdict, 'CommitRefused');
  expect(await page.evaluate(() => probe.faults)).toEqual(['InvalidStateError']);
  expect(trace).toEqual({
    disconnectedDuringPatch: true,
    dialogClosedBeforeDomRollback: true,
    popoverStillClosedBeforeDomRollback: true,
    reentryDeferredDuringRollback: true,
    reconnectedInDomRollback: true,
    dialogOpenAfter: false,
    popoverConnectedAfter: true,
    popoverOpenAfter: true,
  });
  await settled(page);
  const after = {
    dialogOpen: trace.dialogOpenAfter,
    popoverOpen: trace.popoverOpenAfter,
  };
  const expected = {dialogOpen: false, popoverOpen: true};
  // A patch can leave stale text at 1. Two accepted advances must reach 2 from the saved count.
  const recovery = await recover(page, before);
  const next = await recover(page, {count: recovery.count});
  return {before: expected, after, extra: {recovery: recovery.fromSavedCount, next: next.count === '2'},
    detail: {verdict, trace, recovery, next}};
}

const detachedPopover = 'releaseDialogs detached popover restored after dom rollback';
add(detachedPopover, 'interaction', detachedPopoverRollback);
const abortGuard = '_df=null;dialogBusy=0;dialogCommands=_dc;';
add(detachedPopover + ' rejects a stuck dialog guard', 'interaction', detachedPopoverRollback, modes, {
  from: abortGuard, to: '_df=null;dialogCommands=_dc;', failures: ['next'],
});

add('releaseDialogs post-commit earlier enabled button moves focus forward', 'interaction', async (page, url, mode) => {
  await ready(page, url);
  const before = await draft(page);
  await page.evaluate(() => {
    const dialog = probe.by('dialog');
    const first = document.createElement('button');
    first.dataset.k = 'synth-first';
    first.setAttribute('data-testid', 'dialog-first-btn');
    first.disabled = true;
    first.remove = () => {};
    const second = document.createElement('button');
    second.dataset.k = 'synth-second';
    second.setAttribute('data-testid', 'dialog-second-btn');
    second.remove = () => {};
    dialog.append(first, second);
    probe.onCountWrite(() => { first.disabled = false; });
    const origShowModal = dialog.showModal.bind(dialog);
    dialog.showModal = function () {
      origShowModal();
      // During showModal(), first is disabled so browser focuses second.
      probe.beforeCommitOnSecond = document.activeElement === second;
    };
  });
  const verdict = await press(page, 'reveal');
  developmentVerdict(mode, verdict, 'Accepted');
  await settled(page);
  const state = await page.evaluate(() => ({
    open: probe.by('dialog').open,
    beforeCommitOnSecond: probe.beforeCommitOnSecond,
    afterCommitOnFirst: document.activeElement === probe.by('dialog-first-btn'),
  }));
  expect(state).toEqual({open: true, beforeCommitOnSecond: true, afterCommitOnFirst: true});
  const after = await page.evaluate(() => ({...probe.snapshot(), count: probe.by('count').textContent}));
  const expected = {
    ...before,
    draftNode: false,
    paneNode: false,
    value: null,
    selection: null,
    focus: false,
    scroll: null,
    count: '1',
  };
  const recovery = await recover(page, expected);
  return {before: expected, after, extra: {recovery: recovery.fromSavedCount}, detail: {verdict, state, recovery}};
});

for (const fault of ['moved cursor', 'invalid attribute', 'invalid tag']) {
  add('patch ' + fault, 'interaction', async (page, url, mode) => {
    await ready(page, url);
    const before = await draft(page);
    await page.evaluate(fault => {
      const cursor = probe.by('cursor'), parent = cursor.parentNode;
      const setAttribute = Element.prototype.setAttribute, create = document.createElement;
      const insert = Node.prototype.insertBefore, count = probe.by('count');
      if (fault === 'invalid tag') {
        document.createElement = function (tag, ...args) {
          if (count.textContent === '0') return create.call(this, tag, ...args);
          document.createElement = create;
          try { return create.call(this, 'invalid tag'); }
          catch (error) { probe.faults.push(error.name); throw error; }
        };
      } else {
        Element.prototype.setAttribute = function (name, value) {
          if (name !== 'data-testid' || value !== 'extra') return setAttribute.call(this, name, value);
          Element.prototype.setAttribute = setAttribute;
          if (fault === 'moved cursor') {
            const listener = () => document.createDocumentFragment().append(cursor);
            parent.addEventListener('before-row-connect', listener, {once: true});
            parent.dispatchEvent(new Event('before-row-connect'));
          }
          try { return setAttribute.call(this, fault === 'invalid attribute' ? 'invalid name' : name, value); }
          catch (error) { probe.faults.push(error.name); throw error; }
        };
        if (fault === 'moved cursor') Node.prototype.insertBefore = function (node, sibling) {
          try { return insert.call(this, node, sibling); }
          catch (error) {
            if (this === parent && sibling === cursor) {
              probe.faults.push(error.name);
              Node.prototype.insertBefore = insert;
              insert.call(parent, cursor, null);
            }
            throw error;
          }
        };
      }
    }, fault);
    const verdict = await press(page, 'insert');
    developmentVerdict(mode, verdict, 'CommitRefused');
    expect(await page.evaluate(() => probe.faults)).toEqual([
      fault === 'moved cursor' ? 'NotFoundError' : 'InvalidCharacterError',
    ]);
    const after = await page.evaluate(() => probe.snapshot());
    const recovery = await recover(page, before);
    return {before, after, extra: {recovery: recovery.fromSavedCount}, detail: {verdict, recovery}};
  });
}

add('tick clock release', 'interaction', async (page, url, mode) => {
  await page.addInitScript(() => {
    const original = setTimeout.bind(window);
    globalThis.clockCalls = [];
    globalThis.exactClock = {
      now: () => globalThis.clockNow ?? performance.now(),
      clear: handle => clearTimeout(handle),
      set(callback, delay) {
        clockCalls.push(delay);
        if (globalThis.refuseClock) {
          globalThis.refuseClock = false;
          try { return original(Symbol('uncoercible handler'), delay); }
          catch (error) { probe.faults.push(error.name); throw error; }
        }
        return original(callback, delay);
      },
    };
  });
  await ready(page, url);
  const before = await draft(page);
  await page.evaluate(() => {
    globalThis.refuseClock = true;
    globalThis.clockNow = 0;
  });
  const verdict = await press(page, 'arm');
  developmentVerdict(mode, verdict, 'CommitRefused');
  const trigger = await page.evaluate(() => ({faults: probe.faults, calls: clockCalls}));
  expect(trigger.faults).toEqual(['TypeError']);
  expect(trigger.calls).toEqual([300]);
  const after = await page.evaluate(() => probe.snapshot());
  const retry = await page.evaluate(() => {
    globalThis.clockNow = 100;
    const verdict = probe.press('arm');
    return {verdict, count: probe.snapshot().count, delays: clockCalls.slice()};
  });
  developmentVerdict(mode, retry.verdict, 'Accepted');
  expect(retry.delays).toHaveLength(2);
  return {before, after, extra: {deadline: retry.delays[1] === 300, recovery: retry.count === '1'},
    detail: {verdict, retry}};
});

add('releaseDialogs clock throw after reconcileDialogs rolls back modal', 'interaction', async (page, url, mode) => {
  await page.addInitScript(() => {
    const original = setTimeout.bind(window);
    globalThis.exactClock = {
      now: () => globalThis.clockNow ?? performance.now(),
      clear: handle => clearTimeout(handle),
      set(callback, delay) {
        if (globalThis.refuseClock) {
          globalThis.refuseClock = false;
          try { return original(Symbol('uncoercible handler'), delay); }
          catch (error) { probe.faults.push(error.name); throw error; }
        }
        return original(callback, delay);
      },
    };
  });
  await ready(page, url);
  await page.evaluate(() => { globalThis.clockNow = 0; });
  developmentVerdict(mode, await press(page, 'arm'), 'Accepted');
  const before = await draft(page);
  await page.evaluate(() => {
    const pop = document.createElement('div');
    pop.setAttribute('popover', 'auto');
    pop.setAttribute('data-testid', 'auto-popover-clock');
    pop.remove = () => {};
    document.body.append(pop);
    pop.showPopover();
    if (!pop.matches(':popover-open')) throw Error('Expected open auto popover');
    // Force /*clock.release*/ (which runs AFTER commitView() and reconcileDialogs()) to throw.
    globalThis.refuseClock = true;
  });
  const verdict = await press(page, 'reveal');
  developmentVerdict(mode, verdict, 'CommitRefused');
  expect(await page.evaluate(() => probe.faults)).toEqual(['TypeError']);
  const rollback = await page.evaluate(() => ({
    dialogOpen: probe.by('dialog').open,
    popoverRestored: probe.by('auto-popover-clock').matches(':popover-open'),
  }));
  // Post-commitView clock throws leave DOM text at the pre-rollback render (tracked by
  // `tick clock release` in awaited.json), so verify modal/popover rollback directly and
  // verify JS slot rollback (`count` stayed 1 so recovery advances it to 2) via `recover`.
  const recovery = await recover(page, before);
  return {
    before: {dialogOpen: false, popoverRestored: true},
    after: rollback,
    extra: {recovery: recovery.fromSavedCount},
    detail: {verdict, rollback, recovery},
  };
});

add('timer turn releaseDialogs', 'interaction', async (page, url, mode) => {
  await ready(page, url);
  await showPopover(page);
  await draft(page);
  const {before, verdict} = await page.evaluate(() => ({
    verdict: probe.press('arm'), before: probe.snapshot(),
  }));
  developmentVerdict(mode, verdict, 'Accepted');
  expect(before.count).toBe('1');
  await page.waitForFunction(() => probe.faults.length === 1);
  expect(await page.evaluate(() => probe.faults)).toEqual(['InvalidStateError']);
  const after = await page.evaluate(() => probe.snapshot());
  await page.evaluate(() => probe.by('dialog').hidePopover());
  const recovery = await recover(page, before);
  return {before, after, extra: {recovery: recovery.fromSavedCount}, detail: {recovery}};
});

function rejectHistory(api, when) {
  const object = api === 'updateCurrentEntry' ? Navigation.prototype : History.prototype;
  const native = object[api];
  object[api] = function (...args) {
    if (!when(...args)) return native.apply(this, args);
    object[api] = native;
    try {
      if (api === 'updateCurrentEntry') {
        return native.call(this, {state: {...args[0].state, uncloneable: () => {}}});
      }
      return native.call(this, args[0], '', 'https://publication.example/detail');
    } catch (error) {
      probe.faults.push(error.name);
      throw error;
    }
  };
}

for (const api of ['pushState', 'updateCurrentEntry']) {
  add('stamp ' + api, 'route', async (page, url, mode) => {
    await ready(page, url);
    const before = await draft(page);
    await page.evaluate(`(${rejectHistory})(${JSON.stringify(api)}, () => ${api === 'pushState' ? 'true' : 'location.pathname === "/detail"'})`);
    const verdict = await press(page, 'move');
    developmentVerdict(mode, verdict, 'CommitRefused');
    expect(await page.evaluate(() => probe.faults)).toEqual([api === 'pushState' ? 'SecurityError' : 'DataCloneError']);
    // Chromium clears focus from the covered draft after updating layout.
    await settled(page);
    const after = await page.evaluate(() => probe.snapshot());
    const recovery = await recover(page, before);
    return {before, after, extra: {recovery: recovery.fromSavedCount}, detail: {verdict, recovery}};
  });
}

add('scopeRetire before releaseDialogs', 'route', async (page, url, mode) => {
  await page.addInitScript(() => {
    const remove = Map.prototype.delete;
    Map.prototype.delete = function (key) {
      const retired = globalThis.probe?.retired;
      if (retired && String(key).startsWith('binding:') && this.get(key)?.value === 'typed draft') {
        retired.push(String(key));
      }
      return remove.call(this, key);
    };
  });
  await ready(page, url);
  await showPopover(page);
  const before = await draft(page);
  await page.evaluate(() => {probe.retired = [];});
  const verdict = await press(page, 'retire');
  developmentVerdict(mode, verdict, 'CommitRefused');
  const {faults, retired} = await page.evaluate(() => ({faults: probe.faults, retired: probe.retired}));
  expect(faults).toEqual(['InvalidStateError']);
  const after = await page.evaluate(() => probe.snapshot());
  const recovery = await recover(page, before);
  return {before, after, extra: {recovery: recovery.fromSavedCount, retired: retired.length === 0},
    detail: {verdict, retired, recovery}};
});

add('currententrychange re-entrant preparation', 'route', async (page, url, mode) => {
  await ready(page, url);
  const before = await draft(page);
  const {verdict, nested, capturedHistory} = await page.evaluate(() => {
    const nested = [];
    let capturedHistory;
    navigation.addEventListener('currententrychange', () => {
      capturedHistory = probe.snapshot().history;
      const count = probe.by('count').textContent;
      const verdict = probe.press('advance');
      nested.push([count, probe.by('count').textContent, verdict]);
    }, {once: true});
    const verdict = probe.press('refuse-move');
    return {verdict, nested, capturedHistory};
  });
  expect(nested).toHaveLength(1);
  developmentVerdict(mode, verdict, 'CommitRefused');
  expect(nested[0][0]).toBe(before.count);
  expect(capturedHistory.slice(0, 3)).toEqual(before.history.slice(0, 3));
  // The listener runs after departure captures focus and scroll for the current entry.
  before.history = capturedHistory;
  before.count = String(Number(before.count) + 1);
  const after = await page.evaluate(() => probe.snapshot());
  const recovery = await recover(page, before);
  return {before, after, extra: {recovery: recovery.fromSavedCount, synchronousWrite: nested[0][0] === nested[0][1]},
    detail: {verdict, nested, recovery}};
});

for (const fixture of ['delivery', 'scalar-delivery']) {
  add('failedTurn ' + fixture, fixture, async (page, url, mode) => {
    let respond;
    const offered = new Promise(resolve => respond = resolve);
    await page.route('https://publication.example/reply', route => {
      respond(route);
    });
    await ready(page, url);
    await draft(page);
    const before = await page.evaluate(() => {
      const set = Map.prototype.set, report = console.error, fetch = window.fetch, then = Promise.prototype.then;
      const deliveries = new WeakSet();
      window.fetch = function (address, ...args) {
        const pending = fetch.call(this, address, ...args);
        if (address === 'https://publication.example/reply') deliveries.add(pending);
        return pending;
      };
      Promise.prototype.then = function (accept, refuse) {
        if (!deliveries.has(this)) return then.call(this, accept, refuse);
        const next = then.call(this, typeof accept === 'function' ? value => {
          const result = accept(value);
          if (value?.status === 200) then.call(Promise.resolve(result), verdict => {
            if (typeof verdict === 'string') probe.deliveryVerdict = verdict;
          }, () => {});
          return result;
        } : accept, refuse);
        deliveries.add(next);
        return next;
      };
      probe.cache = [];
      probe.reported = [];
      Map.prototype.set = function (key, entry) {
        if (entry?.value?.attrs?.['data-testid'] === 'failed') probe.cache.push({map: this, key, entry});
        return set.call(this, key, entry);
      };
      console.error = function (error, ...rest) {
        probe.reported.push(error?.message ?? String(error));
        return report.call(this, error, ...rest);
      };
      const verdict = probe.press('request');
      return {verdict, snapshot: probe.snapshot()};
    });
    developmentVerdict(mode, before.verdict, 'Accepted');
    const reply = await offered;
    expect(before.snapshot.pending).toBe('true');
    await reply.fulfill({json: fixture === 'delivery' ? {divisor: 0} : 0,
      headers: {'access-control-allow-origin': '*'}});
    await page.waitForFunction(() => probe.reported.length > 0 && typeof probe.deliveryVerdict === 'string');
    const outcome = await page.evaluate(() => ({
      errors: probe.reported,
      unpublished: probe.cache.some(({map, key, entry}) => map.get(key) === entry && entry.value.text === 'true'),
      verdict: probe.deliveryVerdict,
      exposedVerdict: document.body.exact?.verdict ?? null,
    }));
    expect(outcome.errors).toEqual(['RangeCount']);
    expect(['CommitRefused', 'Accepted']).toContain(outcome.verdict);
    developmentVerdict(mode, outcome.exposedVerdict, outcome.verdict);
    const after = await page.evaluate(() => probe.snapshot());
    const blocked = await recover(page, before.snapshot);
    developmentVerdict(mode, blocked.verdict, 'CommitRefused');
    expect(blocked.count).toBe(before.snapshot.count);
    const reset = await press(page, 'reset');
    developmentVerdict(mode, reset, 'Accepted');
    expect(await page.getByTestId('pending').textContent()).toBe('false');
    const recovery = await recover(page, before.snapshot);
    return {before: before.snapshot, after, extra: {unpublishedCache: !outcome.unpublished,
      recovery: recovery.fromSavedCount, deliveryVerdict: outcome.verdict === 'CommitRefused'}, detail: {outcome, recovery}};
  });
}

for (const abort of [false, true]) {
  add(abort ? 'delivery native abort control' : 'delivery accepted control', 'delivery',
    async (page, url, mode) => {
      const urlOfReply = 'https://publication.example/reply';
      let receive;
      const offered = new Promise(resolve => receive = resolve);
      await page.route(urlOfReply, route => { receive(route); });
      await ready(page, url);
      const before = await draft(page);
      developmentVerdict(mode, await press(page, 'request'), 'Accepted');
      const route = await offered;
      if (abort) {
        const failed = page.waitForEvent('requestfailed', request => request.url() === urlOfReply);
        developmentVerdict(mode, await press(page, 'reset'), 'Accepted');
        expect((await failed).failure()?.errorText).toBe('net::ERR_ABORTED');
      } else {
        await route.fulfill({json: {divisor: 4}, headers: {'access-control-allow-origin': '*'}});
        await page.waitForFunction(() => probe.by('last')?.textContent === '3');
        before.last = '3';
      }
      await settled(page);
      const after = await page.evaluate(() => probe.snapshot());
      const recovery = await recover(page, before);
      return {before, after, extra: {recovery: recovery.fromSavedCount}, detail: {recovery}};
    });
}

add('drawing commitView wrapper', 'drawing', async (page, url) => {
  await ready(page, url);
  await page.waitForFunction(() => probe.by('first-canvas')?.querySelector('canvas')?.getAttribute('aria-hidden') === 'true');
  const before = await draft(page);
  await page.evaluate(() => {
    const observe = ResizeObserver.prototype.observe;
    ResizeObserver.prototype.observe = function (target) {
      if (target !== probe.by('next-canvas')) return observe.call(this, target);
      ResizeObserver.prototype.observe = observe;
      try { return observe.call(this, null); }
      catch (error) { probe.faults.push(error.name); throw error; }
    };
  });
  const verdict = await press(page, 'redraw');
  const faults = await page.evaluate(() => ({faults: probe.faults, errors: probe.errors}));
  expect(faults.faults).toEqual(['TypeError']);
  const after = await page.evaluate(() => probe.snapshot());
  const recovery = await recover(page, before);
  return {before, after, extra: {unhandledError: faults.errors.length === 0, recovery: recovery.fromSavedCount},
    detail: {verdict, recovery, faults}};
});

todo('a refused first routed turn still delivers its staged controls', 'route', async (page, url) => {
  const html = await (await fetch(url)).text();
  const activation = [...html.matchAll(/<script>([\s\S]*?)<\/script>/g)]
    .filter(([, script]) => script.includes('function commitView()'));
  expect(activation).toHaveLength(1);
  let resume;
  const held = new Promise(resolve => resume = resolve);
  await page.route(url, route => route.fulfill({contentType: 'text/html', body:
    html.replace(activation[0][0], '<script src="/activation.js"></script>')}));
  await page.route(url + 'activation.js', async route => {
    await held;
    await route.fulfill({contentType: 'text/javascript', body: activation[0][1]});
  });
  await page.goto(url, {waitUntil: 'commit'});
  let before;
  try {
    before = await draft(page);
    await page.evaluate(() => {
      const native = Navigation.prototype.updateCurrentEntry;
      probe.historyAttempts = 0;
      probe.restoreHistory = () => { Navigation.prototype.updateCurrentEntry = native; };
      Navigation.prototype.updateCurrentEntry = function (options) {
        if (++probe.historyAttempts !== 1) return native.call(this, options);
        try { return native.call(this, {state: {...options.state, uncloneable: () => {}}}); }
        catch (error) { probe.faults.push(error.name); throw error; }
      };
    });
  } finally { resume(); }
  let observed;
  try {
    await page.waitForLoadState();
    await page.waitForFunction(() => probe.faults.length > 0, {}, {timeout: 4000});
    await settled(page);
    observed = await page.evaluate(() => ({
      after: probe.snapshot(), attempts: probe.historyAttempts, faults: probe.faults,
    }));
  } finally {
    await page.evaluate(() => probe.restoreHistory());
  }
  expect(observed.faults).toEqual(['DataCloneError']);
  expect(observed.attempts, 'the refused first turn attempts one history write').toBe(1);
  expect(observed.after).toEqual(before);
  const recovery = await recover(page, before);
  expect(recovery.fromSavedCount).toBe(true);
  const record = await page.evaluate(() => navigation.currentEntry.getState());
  const [visit, , address] = record.router.stack.at(-1);
  expect(address).toBe('/');
  expect(record.kept[visit]).toEqual(['']);
});

add('handoff install stamp', 'handoff', async (page, url, mode) => {
  await ready(page, url);
  const before = await draft(page);
  await page.evaluate(`(${rejectHistory})('updateCurrentEntry', options => !!options.state.router)`);
  const result = await page.evaluate(() => navigation.navigate('/detail').finished.then(
    () => 'finished', error => error.name));
  expect(await page.evaluate(() => probe.faults)).toEqual(['DataCloneError']);
  if (mode === 'release') expect(result).toBe('DataCloneError');
  await settled(page);
  const after = await page.evaluate(() => probe.snapshot());
  const recovery = await recover(page, before);
  return {before, after, extra: {recovery: recovery.fromSavedCount}, detail: {result, recovery}};
});

add('handoff aborted fetch control', 'handoff', async (page, url) => {
  let begin, resume;
  const started = new Promise(resolve => begin = resolve);
  const held = new Promise(resolve => resume = resolve);
  await page.route('**/regions/*.js', async route => {
    begin();
    await held;
    try { await route.continue(); } catch (error) {
      if (!/closed|abort|handled/i.test(error.message)) throw error;
    }
  });
  try {
    await ready(page, url);
    const before = await draft(page);
    await page.evaluate(() => {
      navigation.addEventListener('navigate', event => {
        if (new URL(event.destination.url).pathname === '/detail') {
          event.signal.addEventListener('abort', () => { probe.aborted = true; }, {once: true});
        }
      }, {once: true});
      probe.finished = navigation.navigate('/detail').finished.then(() => 'finished', error => error.name);
    });
    await started;
    await page.evaluate(() => window.stop());
    expect(await page.evaluate(() => probe.finished)).toBe('AbortError');
    expect(await page.evaluate(() => probe.aborted)).toBe(true);
    const after = await page.evaluate(() => probe.snapshot());
    const recovery = await recover(page, before);
    return {before, after, extra: {recovery: recovery.fromSavedCount}, detail: {recovery}};
  } finally { resume(); }
}, ['release']);

function failureProbe(html, fixture, mode, seed) {
  const once = (from, to) => {
    expect(html.split(from)).toHaveLength(2);
    html = html.replace(from, to);
  };
  const late = fixture === 'failure-late';
  const viewport = fixture === 'failure-viewport';
  if (late) once('function initialize(){if(!initialized', 'function initialize(){if(!initialized&&(globalThis.startLate||resources[0].value===true)');
  const rows = `resources.map(({enabled,failed,pending,members,active,family,value,failure,key,gone})=>
    ({enabled,failed,pending,members,active:!!active,family,value,failure,key,gone}))`;
  const countViewport = viewport && mode === 'development' ? `
    let counts;
    globalThis.countViewport=()=>{counts={frames:0,writes:0,start:performance.now()}};
    const begin=viewportBegin,remember=viewportRemember;
    viewportBegin=()=>{if(counts)counts.frames++;begin()};
    viewportRemember=key=>{if(counts)counts.writes++;remember(key)};
    const takeCounts=()=>{const {frames,writes,start}=counts;counts=undefined;return {frames,writes,ms:performance.now()-start}};
  ` : '';
  const adopt = 'adopt(r,view());';
  once(adopt, `${countViewport}const recoverFailure=failedTurn;failedTurn=(...args)=>{
    const before=${rows}, deliveryError=turn.error?.message;
    ${viewport ? `const regions=[...viewportRegions],window=windowLists.get(probe.by('windowed'));
      const measured=()=>[...window.slots.keys()].map(i=>[window.next[i].key,window.measured(window.next[i].key),window.offsetAt(i)]);
      const measurements=JSON.stringify(measured());` : ''}
    globalThis.startLate=true;
    const result=recoverFailure(...args);
    ${seed === 'leak-window' ? 'window.rail.style.height=1+window.rail.offsetHeight+"px";' : ''}
    globalThis.startLate=false;
    (globalThis.failures??=[]).push({before,after:${rows},result,deliveryError,
      pending:mutations.map(m=>m.pending),forced:[...forced]${late ? ',late:[initialized,read().at(-1)]' : ''}
      ${viewport ? ',sameRegions:regions.length===viewportRegions.size&&regions.every(([key,row])=>viewportRegions.get(key)===row)' : ''}
      ${viewport ? ',sameMeasurements:measurements===JSON.stringify(measured()),measured:JSON.parse(measurements).filter(row=>row[1]).length' : ''}
      ${countViewport ? ',counts:takeCounts()' : ''}});
    return result;
  };${adopt}`);
  if (seed === 'never-restore') once('if(saved)', 'if(false)');
  if (seed === 'no-viewport-frame') once('viewportBegin();try{', 'try{');
  if (seed === 'extra-viewport-frame') once('viewportBegin();try{', 'viewportBegin();viewportEnd();viewportBegin();try{');
  return html;
}

async function failurePage(fixture, mode, run, seed) {
  const page = await browser.newPage();
  const requests = [];
  const requested = async index => {
    const deadline = performance.now() + 2000;
    while (!requests[index] && performance.now() < deadline) await Bun.sleep(10);
    expect(requests.length).toBeGreaterThan(index);
  };
  const errors = [];
  try {
    await page.addInitScript(observe);
    page.on('console', message => {
      if (message.type() === 'error') errors.push(message.text());
    });
    await page.route('https://publication.example/**', route => {
      requests.push({path: new URL(route.request().url()).pathname, route});
    });
    const url = new URL(sites.get(fixture + '/' + mode).url.href);
    if (seed) url.searchParams.set('seed', seed);
    await page.goto(url.href);
    const reply = async (index, path, status, value = false) => {
      await requested(index);
      expect(requests[index].path).toBe(path);
      await requests[index].route.fulfill({status, json: value, headers: {'access-control-allow-origin': '*'}});
    };
    const refusal = async () => {
      await page.waitForFunction(() => globalThis.failures?.length === 1, undefined, {timeout: 2000});
      const outcome = await page.evaluate(() => globalThis.failures[0]);
      if (seed !== 'never-restore') expect(outcome.result).toBe('CommitRefused');
      expect(outcome.deliveryError).toBe('RangeCount');
      expect(errors.some(e => e.includes(outcome.deliveryError))).toBe(true);
      return outcome;
    };
    await run(page, reply, refusal, requests, requested);
  } finally {
    await page.close();
  }
}

for (const mode of modes) {
  test('failure preparation restores the local/' + mode, async () => {
    for (const seed of [undefined, 'never-restore']) {
      await failurePage('failure-local', mode, async (page, reply, refusal) => {
        await reply(0, '/read', 500);
        await refusal();
        expect(await page.getByTestId('local').count()).toBe(0);
        developmentVerdict(mode, await press(page, 'recover'), seed ? 'CommitRefused' : 'Accepted');
        expect(await page.getByTestId('local').allTextContents()).toEqual(seed ? [] : ['1']);
      }, seed);
    }
  });

  test('failure preparation restores the late slot/' + mode, async () => {
    for (const seed of [undefined, 'never-restore']) {
      await failurePage('failure-late', mode, async (page, reply, refusal) => {
        await reply(0, '/read', 500);
        const failed = await refusal();
        developmentVerdict(mode, await press(page, 'stop'), 'Accepted');
        developmentVerdict(mode, await press(page, 'retry'), 'Accepted');
        await reply(1, '/read', 200, true);
        await settled(page);
        expect(await page.getByTestId('late').textContent()).toBe(seed ? 'placeholder' : 'loaded');
        expect(failed.late).toEqual(seed ? [true, 'placeholder'] : [false, null]);
      }, seed);
    }
  });

  test('failure preparation restores the kept draft before a history stamp/' + mode, async () => {
    for (const seed of [undefined, 'never-restore']) {
      await failurePage('failure-kept', mode, async (page, reply, refusal) => {
        const history = () => page.evaluate(() => Object.values(navigation.currentEntry.getState().kept).flat());
        expect(await history()).toEqual([]);
        await reply(0, '/read', 500);
        await refusal();
        expect(await history()).toEqual([]);
        developmentVerdict(mode, await press(page, 'recover'), 'Accepted');
        expect(await page.getByTestId('draft').count()).toBe(0);
        expect(await history()).toEqual(seed ? ['uncommitted draft'] : []);
      }, seed);
    }
  });

  test('failure preparation restores keyed members and families/' + mode, async () => {
    for (const seed of [undefined, 'never-restore']) {
      await failurePage('failure-keyed', mode, async (page, reply, refusal, requests) => {
        await reply(0, '/read/one', 500);
        const failed = await refusal();
        const expected = structuredClone(failed.before);
        expect(expected).toHaveLength(4);
        expect(expected[0].members).toEqual([2]);
        expect(expected[1].members).toEqual([3]);
        Object.assign(expected[2], {active: false, failed: true, pending: false, failure: ['error', 'RangeCount', '']});
        if (seed) {
          expect(failed.after[1]).toMatchObject({failed: false, pending: true});
          expect(failed.after[3]).toMatchObject({enabled: true, active: true});
          expect(failed.after).not.toEqual(expected);
        } else {
          expect(failed.after).toEqual(expected);
        }
        await settled(page);
        expect(requests.map(r => r.path)).toEqual(['/read/one']);
        expect(await page.getByTestId('second').textContent()).toBe('false');
      }, seed);
    }
  });

  test('failure preparation clears the mutation refresh before the next turn/' + mode, async () => {
    await failurePage('failure-refresh', mode, async (page, reply, refusal, requests, requested) => {
      await reply(0, '/read/one', 200, true);
      await settled(page);
      developmentVerdict(mode, await press(page, 'save'), 'Accepted');
      await requested(1);
      expect(await page.getByTestId('pending').textContent()).toBe('true');
      await reply(1, '/write/one', 500);
      const failed = await refusal();
      expect(failed.pending).toEqual([false]);
      expect(failed.forced).toEqual([]);
      expect(failed.after).toEqual(failed.before);
      developmentVerdict(mode, await press(page, 'recover'), 'Accepted');
      expect(await page.getByTestId('pending').textContent()).toBe('false');
      await settled(page);
      expect(requests.map(r => r.path)).toEqual(['/read/one', '/write/one']);
      developmentVerdict(mode, await press(page, 'refresh'), 'Accepted');
      await requested(2);
      expect(requests.map(r => r.path)).toEqual(['/read/one', '/write/one', '/read/one']);
      await reply(2, '/read/one', 200, true);
    });
  });
}


for (const mode of modes) {
  test('failure preparation restores viewport range records/' + mode, async () => {
    const seeds = [undefined, 'no-viewport-frame', 'leak-window'];
    if (mode === 'development') seeds.push('extra-viewport-frame');
    for (const size of [8, 64]) for (const seed of seeds) {
      await failurePage('failure-viewport', mode, async (page, reply, refusal) => {
        if (size === 64) developmentVerdict(mode, await press(page, 'expand'), 'Accepted');
        expect(await page.getByTestId('stable-row').count()).toBe(size);
        const window = page.getByTestId('windowed');
        await window.evaluate(node => { node.scrollTop = 76; });
        const snapshot = () => window.evaluate(node => ({
          extent:node.scrollHeight, scroll:node.scrollTop,
          rows:[...node.querySelectorAll('[data-testid^=window-row-]')].map(row=>[
            row.dataset.testid,row.getBoundingClientRect().top-node.getBoundingClientRect().top
          ]),
        }));
        await page.waitForFunction(() => new Promise(resolve => requestAnimationFrame(
          () => requestAnimationFrame(() => requestAnimationFrame(() => resolve(true))))));
        const before = await snapshot();
        expect(before.rows.length).toBeGreaterThan(0);
        expect(before.rows.length).toBeLessThan(size);
        if (mode === 'development') await page.evaluate(() => countViewport());
        await reply(0, '/read', 500);
        const failed = await refusal();
        expect(failed.sameRegions).toBe(seed !== 'no-viewport-frame');
        expect(failed.sameMeasurements).toBe(true);
        expect(failed.measured).toBeGreaterThan(0);
        expect(JSON.stringify(await snapshot()) === JSON.stringify(before)).toBe(seed !== 'leak-window');
        if (mode === 'development') {
          const {frames, writes, ms} = failed.counts;
          expect(frames).toBe(seed === 'extra-viewport-frame' ? 3 : seed === 'no-viewport-frame' ? 1 : 2);
          expect(writes).toBe(2);
          console.info('FAILURE_VIEWPORT', {size, seed, frames, writes, ms});
        }
        expect(await page.getByTestId('row').allTextContents()).toEqual(['ready']);
        developmentVerdict(mode, await press(page, 'recover'), 'Accepted');
        expect(await page.getByTestId('row').allTextContents()).toEqual(['failed']);
        expect(await page.getByTestId('stable-row').count()).toBe(size);
      }, seed);
    }
  }, 10000);

  test('failure preparation late slot keeps its normal startup value/' + mode, async () => {
    await failurePage('failure-late', mode, async (page, reply) => {
      expect(await page.getByTestId('late').textContent()).toBe('placeholder');
      await reply(0, '/read', 200, true);
      await page.waitForFunction(() => probe.by('resource')?.textContent === 'Loaded');
      expect(await page.getByTestId('late').textContent()).toBe('placeholder');
    }, 'native');
  });
}
