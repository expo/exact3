// The checked writes have their own packaged reading in session/web/tests/checked-writes.mjs.
// CARGO_INCREMENTAL=0 bun apps/forma-workload/tests/web-reading.mjs /tmp/forma-web-reading.json
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { cpSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { cdpBrowser } from '../../../tools/browser/launch.mjs';
import { firstPaintAfter, rendererAt, rendererFrames } from '../../../web/tests/bar-frames.mjs';
import { documentFor } from '../../../web/tests/routes-publication.mjs';
import { fixtureReady } from '../../../web/tests/support/browser.mjs';
import { bakeEnv, browserEnv, command, connect, passed, profile, root, trace } from './web-browser.mjs';

const fromRoot = path => readFileSync(join(root, path), 'utf8');
export const workload = Bun.TOML.parse(fromRoot('apps/forma-workload/session.toml'));
export const profiles = {
  unthrottled: { viewport: [1280, 900], cpu_slowdown: 1 },
  mobile_lab: Bun.TOML.parse(fromRoot('apps/web-fixture/bar.toml')).profiles.mobile_lab,
};
const step = id => workload.step.find(row => row.id === id);
const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const text = (app, name) => readFileSync(join(app, name), 'utf8');
const source = app => text(app, 'app.contract');
const authoredFiles = app => readdirSync(app).sort()
  .filter(name => name.endsWith('.contract') || name === 'app.forma');
const snapshot = (app, files = authoredFiles(app)) =>
  Object.fromEntries(files.map(name => [name, hash(readFileSync(join(app, name)))]));
const ok = async (app, env, ...args) => passed(await command(app, env, ...args));

export const style = (page, id, property) => page((id, property) => {
  const el = document.querySelector(`[data-testid="${id}"]`);
  return el ? getComputedStyle(el).getPropertyValue(property) : null;
}, id, property);
const frame = page => page(() => document.body.sessionHost.frame().at);

function result(call) {
  return { ...call, ms: call.end - call.start };
}

async function armFrame(page, timeout = 4000) {
  const before = await frame(page);
  // Arm in the page at the current revision. The host acknowledges after two animation frames.
  await page((presented, timeout) => {
    window.formaFrame = new Promise(resolve => {
      const until = performance.now() + timeout;
      const tick = () => {
        const at = document.body.sessionHost.frame().at;
        if (at.presented > presented) {
          performance.mark('forma-presented');
          resolve({ at, stamp: performance.timeOrigin + performance.now() });
        } else if (performance.now() >= until) resolve(null);
        else requestAnimationFrame(tick);
      };
      requestAnimationFrame(tick);
    });
  }, before.presented, timeout);
  return before;
}

async function advancedFrame(page, before, call) {
  const answer = passed(call);
  const presented = await page(() => window.formaFrame);
  assert(presented, `${call.answer.verb} never reached a presented revision`);
  assert.equal(answer.applied, 'kept');
  assert.equal(presented.at.applied, before.applied + 1);
  assert.equal(presented.at.presented, presented.at.applied);
  assert(presented.stamp >= call.start, 'the frame precedes its input');
  return presented;
}

export async function edit(app, env, page, id, property, value) {
  const before = await armFrame(page);
  const call = await command(app, env, 'set-style', 'web', id, '--property', property, '--value', value);
  const presented = await advancedFrame(page, before, call);
  const { why } = await ok(app, env, 'why', 'web', 'web/publication');
  assert.notEqual(why.build.key, why.build.previous_key);
  assert(why.build.steps.some(s => s.inputs.some(i => i.file === 'app.contract')), JSON.stringify(why));
  return {
    ...result(call), ms: presented.stamp - call.start, presented, before,
    source: snapshot(app), publication: why.build.key, checkpoint: call.answer.result.checkpoint,
  };
}

export function editedFrame(entries, allowLaterFeedback = false) {
  const { clock: start, renderer } = rendererAt(entries, 'forma-apply-start');
  const mark = name => {
    const matches = renderer.filter(event => event.name === name);
    assert.equal(matches.length, 1, name);
    return matches[0];
  };
  mark('forma-apply-start');
  const end = mark('forma-apply-end'), ack = mark('forma-presented');
  const frame = firstPaintAfter(rendererFrames(entries, renderer), end.ts);
  assert(frame?.paint <= ack.ts, 'the edited page did not paint before acknowledging');
  assert(frame.commit >= frame.paint, 'the edited renderer did not commit its paint');
  assert(frame.shown >= frame.commit, 'the edited renderer frame has no Chromium presentation feedback');
  if (!allowLaterFeedback) {
    assert(frame.shown <= ack.ts, 'the edited renderer frame did not reach presentation feedback before acknowledging');
  }
  const paint = renderer.find(event => event.name === 'Paint' && event.ts === frame.paint);
  return { start, end, frame, paint,
    renderer: renderer.filter(event => event.ts >= end.ts && event.ts <= Math.max(ack.ts, frame.shown)) };
}

async function measuredApplication(browser, action, allowLaterFeedback = false) {
  const { page } = browser;
  await page(() => {
    const host = document.body.sessionHost, apply = host.setTokens;
    window.formaRestoreApply = () => { host.setTokens = apply; };
    host.setTokens = function (...tables) {
      window.formaApplyStart = performance.timeOrigin + performance.now();
      performance.mark('forma-apply-start');
      try {
        return apply.call(this, ...tables);
      } finally {
        performance.mark('forma-apply-end');
      }
    };
  });
  let capture;
  try {
    capture = await trace(browser, action);
  } finally {
    await page(() => window.formaRestoreApply());
  }
  const { sample, entries } = capture;
  let observation;
  try {
    observation = editedFrame(entries, allowLaterFeedback);
  } catch (error) {
    error.traceEvents = entries;
    throw error;
  }
  const { start, end, renderer, paint, frame } = observation;
  const startMs = await page(() => window.formaApplyStart);
  const frameMs = startMs + (frame.shown - start.ts) / 1000;
  assert(frameMs >= sample.start, 'the compositor timestamp must follow input');
  if (!allowLaterFeedback) {
    assert(frameMs <= sample.presented.stamp, 'the compositor timestamp must precede acknowledgement');
  }
  const phases = {
    'input to browser apply': startMs - sample.start,
    'apply styles and sites': (end.ts - start.ts) / 1000,
    'apply to compositor presentation': (frame.shown - end.ts) / 1000,
  };
  const browserWork = Object.fromEntries(['UpdateLayoutTree', 'Layout', 'PrePaint', 'Paint'].map(event => [
    event, renderer.filter(e => e.name === event && e.ph === 'X' && e.ts < frame.shown).reduce((ms, e) => ms + e.dur / 1000, 0),
  ]));
  return {
    sample: { ...sample, ms: frameMs - sample.start, acknowledgement_ms: sample.ms,
      compositor: { stamp: frameMs, frame: paint.args?.data?.frame, source_id: frame.source, sequence_number: frame.presented_sequence },
      phases, browserWork },
    entries,
  };
}

export function measuredEdit(app, env, browser, id, property, value) {
  return measuredApplication(browser, () => edit(app, env, browser.page, id, property, value));
}

async function inApp(dir, env, definition, appName, url, visit, prepare) {
  const app = join(realpathSync(dir), appName);
  cpSync(join(root, 'apps', appName), app, { recursive: true });
  if (prepare) writeFileSync(join(app, 'app.contract'), prepare(source(app), app));
  let browser;
  try {
    passed(await command(app, env, 'open', 'web', url));
    browser = await connect(app);
    await profile(browser.cdp, definition);
    return await visit(app, browser);
  } finally {
    browser?.close();
    const closed = await command(app, env, 'close');
    if (browser) passed(closed);
    rmSync(app, { recursive: true, force: true });
  }
}

export function inStarter(dir, env, definition, visit, prepare) {
  return inApp(dir, env, definition, 'forma-starter', '/', visit, prepare);
}

export async function measuredSelection(app, env, { page }) {
  const target = step('select-starter').node;
  assert.equal(await page(id => {
    const box = document.body.sessionHost.node(id).getBoundingClientRect();
    return document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2)
      ?.closest('[data-testid]')?.dataset.testid;
  }, target), target);
  const at = await frame(page);
  const call = await command(app, env, 'select', 'web', target);
  const { selection, checkpoint } = passed(call);
  assert.equal(selection.node.test_id, target);
  assert.equal(selection.presented_revision, at.presented);
  assert.match(selection.source_revision, /^[0-9a-f]{16}$/);
  const authored = readFileSync(join(app, selection.place.file));
  assert.match(authored.subarray(selection.place.start, selection.place.end).toString(), /button testId="starter-primary"/);
  return { ...result(call), checkpoint, source: snapshot(app), frame: at };
}

export async function starterObservations(app, env, carrier) {
  const rows = {}, initial = source(app), input = snapshot(app), initialFrame = await frame(carrier.page);
  const target = step('select-starter').node;
  rows['select-starter'] = await measuredSelection(app, env, carrier);

  const inspect = await command(app, env, 'inspect', 'web', step('inspect-starter').node);
  const inspected = passed(inspect);
  assert.equal(inspected.target, target);
  assert.equal(inspected.text, initial.slice(inspected.place.start, inspected.place.end));
  const { why } = await ok(app, env, 'why', 'web', 'web/publication');
  rows['inspect-starter'] = { ...result(inspect), source: input, frame: initialFrame, publication: why.build.key };

  const explain = await command(app, env, 'why', 'web', step('explain-accent').reader, 'text_color');
  const [trace] = passed(explain).why.style;
  const { record, kind, default: owner } = trace.origin;
  assert.equal(kind, 'omitted');
  assert.equal(owner.owner, 'css');
  assert.equal(record.token, step('explain-accent').token);
  assert.equal(record.dial, step('author-accent').token);
  assert.equal(record.value, 'inherit');
  for (const [key, expected] of Object.entries({
    applying: 'color="control.accent"', alias: 'control.accent = accent', declaration: 'accent: color = inherit',
  })) {
    const range = record[key];
    assert.equal(text(app, range.file).slice(range.start, range.end), expected);
  }
  rows['explain-accent'] = { ...result(explain), source: input, frame: initialFrame, publication: why.build.key };

  return rows;
}

async function starter(dir, env, definition) {
  return inStarter(dir, env, definition, async (app, carrier) => {
    const { browser, page } = carrier;
    const initial = source(app), input = snapshot(app);
    const rows = await starterObservations(app, env, carrier);
    const spacing = step('typed-spacing');
    assert.equal(await style(page, spacing.node, spacing.property), '12px');
    const { sample: layout, entries } = await measuredEdit(app, env, carrier, spacing.node, spacing.property, spacing.value);
    assert.equal(await style(page, spacing.node, spacing.property), '16px');
    assert.equal(source(app), initial.replace('testId="starter" padding=12', 'testId="starter" padding=16'));
    assert.equal(layout.source['app.forma'], input['app.forma']);
    rows[spacing.id] = layout;

    return { browser, rows, entries };
  });
}

const duoReading = workload.web_reading.duo_lab;
const duoFiles = Object.keys(duoReading.inputs);
const duoSteps = workload.step.filter(row => row.app === 'duo-lab').map(row => row.id);
const duoApp = join(root, 'apps/duo-lab');
const scheme = (cdp, value) => cdp('Emulation.setEmulatedMedia', {
  features: [{ name: 'prefers-color-scheme', value }],
});
const twoFrames = () => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
const authoredRange = (app, { file, start, end }) => readFileSync(join(app, file)).subarray(start, end).toString();

async function publish(app, env, out, mode) {
  const flags = mode === 'development' ? ['--dev'] : [];
  const call = await command(app, env, '--static-web', 'build', '.', '--out', out, ...flags);
  const files = call.answer.result?.files.map(row => row.file) ?? [];
  const documents = files.filter(file => file.endsWith('.html'));
  const findings = call.answer.findings;
  return { out, files, documents, verdict: call.answer.verdict,
    refusals: findings.filter(finding => finding.severity === 'error'),
    warnings: findings.filter(finding => finding.severity === 'warning') };
}

function tabAt(id) {
  const node = document.querySelector(`[data-testid="${id}"]`);
  const { x, y, width, height, right, bottom } = node.getBoundingClientRect();
  const viewport = [visualViewport.width, visualViewport.height];
  const [left, top] = [Math.max(x, 0), Math.max(y, 0)];
  const [visibleRight, visibleBottom] = [Math.min(right, viewport[0]), Math.min(bottom, viewport[1])];
  const hit = (x, y) => document.elementFromPoint(x, y)?.closest('[data-testid]')?.dataset.testid ?? null;
  const visibleHit = left < visibleRight && top < visibleBottom
    ? hit((left + visibleRight) / 2, (top + visibleBottom) / 2) : null;
  return { text: node.textContent.trim(), selected: node.getAttribute('aria-selected'),
    panel: node.getAttribute('aria-controls'), centerHit: hit(x + width / 2, y + height / 2),
    visibleHit, box: [x, y, width, height], viewport };
}

function panePaint(id) {
  const other = id.replace(/-primary$/, '-secondary');
  return [...document.querySelectorAll('[data-testid]')].filter(node =>
    [id, other].some(reader => node.dataset.testid === reader || node.dataset.testid.startsWith(reader + '-row-')))
    .map(node => {
      const { x, y, width, height } = node.getBoundingClientRect();
      return [node.dataset.testid, getComputedStyle(node).backgroundColor, x, y, width, height];
    });
}

async function bothSchemes({ page, cdp }, reader) {
  try {
    const colors = {};
    for (const value of ['light', 'dark']) {
      await scheme(cdp, value);
      colors[value] = await page(panePaint, reader);
    }
    return colors;
  } finally {
    await scheme(cdp, 'light');
    await page(twoFrames);
  }
}

function tintDifference(before, after, reader, expected) {
  const out = {};
  for (const value of ['light', 'dark']) {
    assert.equal(before[value].length, 302, 'both 150-row panes and their grounds are visible');
    const changed = before[value].filter((row, index) => row[1] !== after[value][index]?.[1]);
    assert.deepEqual(changed.map(row => row[0]), [reader], `${value}: only the primary ground changes`);
    assert.deepEqual(after[value].map(([id, , ...box]) => [id, ...box]),
      before[value].map(([id, , ...box]) => [id, ...box]), `${value}: tint preserves geometry`);
    out[value] = after[value].find(row => row[0] === reader)[1];
  }
  assert.deepEqual(out, expected);
  return out;
}

async function inspectLab(app, env, browser) {
  const { node, url } = step('inspect-lab');
  const { page } = browser;
  await page(twoFrames);
  const tab = await page(tabAt, node);
  assert.equal(tab.text, 'Arrange');
  assert.equal(tab.selected, 'true');
  assert.equal(tab.panel, 'panel-arrangement');
  assert.equal(await page(() => location.pathname), url);
  const selected = await command(app, env, 'select', 'web', node);
  const call = await command(app, env, 'inspect', 'web', node);
  const { selection } = passed(selected);
  const inspected = passed(call);
  const at = await frame(page);
  assert.equal(selection.node.test_id, node);
  assert.equal(selection.presented_revision, at.presented);
  assert.match(selection.source_revision, /^[0-9a-f]{16}$/);
  assert.equal(inspected.checkpoint, selected.answer.result.checkpoint);
  assert.equal(inspected.target, node);
  assert.equal(inspected.text, authoredRange(app, selection.place));
  assert.equal(inspected.place.file, step('inspect-lab').file);
  return { ...call, ms: call.end - selected.start, selection, at, tab };
}

async function explainPane(app, env, { page, cdp }) {
  const { reader, token, file } = step('explain-pane');
  const at = await frame(page), calls = {}, colors = {};
  let place, declaration;
  try {
    for (const value of ['light', 'dark']) {
      await scheme(cdp, value);
      const call = await command(app, env, 'why', 'web', reader, 'background_color');
      calls[value] = result(call);
      const [answer] = passed(call).why.style;
      assert.equal(answer.origin.kind, 'token');
      assert.equal(answer.origin.name, token);
      const [link] = answer.origin.links;
      assert.equal(link.file, file);
      declaration = authoredRange(app, link);
      assert.equal(declaration, `${token} = light-dark(rgb(0 136 255 / 0.12), rgb(0 145 255 / 0.12))`);
      assert.deepEqual(await frame(page), at);
      colors[value] = await style(page, reader, 'background-color');
      assert.equal(answer.value, colors[value]);
      place = link;
    }
  } finally {
    await scheme(cdp, 'light');
    await page(twoFrames);
  }
  assert.deepEqual(colors, { light: 'rgba(0, 136, 255, 0.12)', dark: 'rgba(0, 145, 255, 0.12)' });
  return { ...calls.light, dark: calls.dark, at, place, declaration, colors };
}

async function selectPanes(app, env, { page }) {
  const { url, file, component } = step('select-panes');
  const gap = 'gap=(anchored ? 0 : 12)';
  const lines = text(app, file).split('\n');
  assert(lines.some(l => l.startsWith(`component ${component}:`) || l.startsWith(`component ${component}(`)));
  const line = lines.findIndex(row => row.includes(gap)) + 1;
  assert(line > 0 && lines.filter(row => row.includes(gap)).length === 1);
  const opened = await command(app, env, 'open', 'web', url);
  assert.equal(passed(opened).url, url);
  await page(twoFrames);
  assert.equal(await page(() => location.pathname), url);
  const looked = await command(app, env, 'lookup', 'web', `${file}:${line}`);
  const lookup = passed(looked);
  const nodes = await page(sites => [...document.body.querySelectorAll('[data-site]')]
    .flatMap((node, number) => {
      if (!sites.includes(Number(node.dataset.site)) || node.closest('[hidden],[inert]') || !node.getClientRects().length)
        return [];
      const css = getComputedStyle(node);
      if (css.gap === '0px') return [];
      const { x, y, width, height } = node.getBoundingClientRect();
      return [{ number, id: node.dataset.testid, gap: css.gap, direction: css.flexDirection, box: [x, y, width, height] }];
    }), lookup.sites);
  assert.equal(nodes.length, 1, JSON.stringify({ lookup, nodes }));
  const [owner] = nodes;
  const target = 'node ' + owner.number;
  const call = await command(app, env, 'select', 'web', target);
  const { selection } = passed(call);
  assert.equal(selection.node.test_id, owner.id);
  assert.equal(selection.node.node, owner.number);
  assert(lookup.nodes.some(node => node.site === selection.node.site && node.test_id === owner.id));
  assert.equal(selection.place.file, file);
  assert(authoredRange(app, selection.place).split('\n')[0].includes(gap));
  assert.equal(selection.presented_revision, (await frame(page)).presented);
  assert.equal(owner.gap, '12px');
  const shownStyle = await ok(app, env, 'style', 'web', '--property', 'row_gap');
  assert.equal(shownStyle.value, owner.gap);
  return { ...call, ms: call.end - opened.start, selection, owner, place: shownStyle.origin.range, target };
}

async function duoWrite(app, env, browser, timing, file, args) {
  const { page } = browser;
  const beforeSource = snapshot(app, duoFiles);
  writeFileSync(timing, '');
  const { sample, entries } = await measuredApplication(browser, async () => {
    const before = await armFrame(page, 15_000);
    const call = await command(app, env, ...args);
    const presented = await advancedFrame(page, before, call);
    await page(twoFrames);
    return { ...result(call), before, presented, ms: presented.stamp - call.start };
  }, true);
  const { why } = await ok(app, env, 'why', 'web', 'web/publication');
  const publication = why.build;
  assert.notEqual(publication.key, publication.previous_key);
  assert(publication.steps.some(row => row.inputs.some(input => input.file === file)));
  const afterSource = snapshot(app, duoFiles);
  const changed = duoFiles.filter(name => beforeSource[name] !== afterSource[name]);
  assert.deepEqual(changed, [file]);
  const stages = readFileSync(timing, 'utf8').trim().split('\n').filter(Boolean).map(JSON.parse);
  assert(stages.length > 0, 'the write must record its preparation stages');
  return { ...sample, beforeSource, afterSource, publication, stages, trace: entries };
}

async function unchangedRefusal(app, env, args, diagnostic) {
  const before = snapshot(app, duoFiles);
  const checkpoint = await ok(app, env, 'checkpoint');
  const call = await command(app, env, ...args);
  assert.notEqual(call.answer.verdict, 'pass');
  assert.deepEqual(call.answer.findings.map(finding => finding.id), [diagnostic]);
  const after = snapshot(app, duoFiles);
  assert.deepEqual(after, before);
  assert.deepEqual(await ok(app, env, 'checkpoint'), checkpoint);
  return { ...result(call), command: ['exact', ...args, '--json'], before, after };
}

async function compareColdRelease(browser, publication, routes, reader) {
  const { page, cdp } = browser;
  const files = new Set(publication.files);
  const table = await Bun.file(join(publication.out, 'routes.json')).json();
  const server = Bun.serve({ hostname: '127.0.0.1', port: 0, fetch(request) {
    const { pathname, search } = new URL(request.url);
    const name = pathname.slice(1);
    const file = files.has(name) ? name : documentFor(table, pathname).document;
    if (!files.has(file)) return new Response(null, { status: 404 });
    const headers = file.endsWith('.html') ? { 'Content-Type': 'text/html' } : {};
    if (search === '?inert') headers['Content-Security-Policy'] = "script-src 'none'";
    return new Response(Bun.file(join(publication.out, file)), { headers });
  } });
  const cold = {};
  try {
    for (const [route, expected] of Object.entries(routes)) {
      cold[route] = {};
      for (const mode of ['inert', 'active']) {
        const url = new URL(route + (mode === 'inert' ? '?inert' : ''), server.url).href;
        await cdp('Page.navigate', { url });
        await fixtureReady({ evaluate: signal => page(signal, url) }, `cold release ${route} ${mode}`,
          url => location.href === url && document.readyState === 'complete');
        await page(twoFrames);
        if (expected.paint) {
          const observed = await bothSchemes(browser, reader);
          const tab = await page(tabAt, step('inspect-lab').node);
          const differences = {};
          for (const value of ['light', 'dark']) {
            const rows = expected.paint[value], seen = observed[value];
            assert.deepEqual(seen.map(row => row[0]), rows.map(row => row[0]));
            const paint = seen.filter((row, index) => row[1] !== rows[index][1]);
            const geometry = seen.filter((row, index) =>
              row.slice(2).some((coordinate, axis) => coordinate !== rows[index][axis + 2]));
            const ground = seen.find(row => row[0] === reader);
            differences[value] = { paint: paint.length, geometry: geometry.length,
              ground, liveGround: rows.find(row => row[0] === reader) };
          }
          cold[route][mode] = { ...differences, tab, liveTab: expected.tab };
        } else {
          const { id, gap, direction, box } = expected;
          const observed = await page(id => {
            const node = document.querySelector(`[data-testid="${id}"]`);
            const { gap, flexDirection } = getComputedStyle(node);
            const { x, y, width, height } = node.getBoundingClientRect();
            return { gap, direction: flexDirection, box: [x, y, width, height] };
          }, id);
          cold[route][mode] = { observed, live: { gap, direction, box } };
        }
      }
    }
    return cold;
  } finally {
    server.stop(true);
  }
}

async function coldChromium(definition, compare) {
  const browser = await cdpBrowser();
  try {
    const { sessionId } = await browser.page();
    const cdp = (method, params) => browser.cdp.send(method, params, sessionId);
    const page = async (fn, ...args) => {
      const expression = `(${fn})(...${JSON.stringify(args)})`;
      const answer = await cdp('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
      assert(!answer.exceptionDetails, JSON.stringify(answer.exceptionDetails));
      return answer.result.value;
    };
    await profile(cdp, definition);
    return await compare({ page, cdp });
  } finally {
    await browser.close();
  }
}

async function duo(dir, env, definition, baseline, checkCold) {
  const timing = join(dir, 'duo-edit.jsonl');
  env = { ...env, EXACT_WEB_EDIT_TIMING: timing };
  const { file, token, value, reader } = step('tint-pane');
  const arrangement = step('inspect-lab').url, panes = step('select-panes').url;
  return inApp(dir, env, definition, 'duo-lab', arrangement, async (app, browser) => {
    const { page } = browser;
    const input = snapshot(app, duoFiles), rows = {};
    assert.deepEqual(input, baseline.input);
    rows['inspect-lab'] = await inspectLab(app, env, browser);
    const explain = rows['explain-pane'] = await explainPane(app, env, browser);
    const priorDesign = text(app, file);
    const bothBefore = await bothSchemes(browser, reader);
    const tint = rows['tint-pane'] = await duoWrite(app, env, browser, timing, file, ['set-token', 'web', token, '--value', value]);
    const tinted = passed(tint);
    const { declaration, place } = explain;
    assert.equal(priorDesign.split(declaration).length, 2);
    const newDeclaration = `${token} = ${value}`;
    assert.equal(text(app, file), priorDesign.replace(declaration, newDeclaration));
    assert.deepEqual(tinted.diff, ['-  ' + declaration, '+  ' + newDeclaration]);
    tint.place = place;
    const bothTinted = await bothSchemes(browser, reader);
    tint.paint = tintDifference(bothBefore, bothTinted, reader,
      { light: 'rgba(36, 95, 147, 0.12)', dark: 'rgba(142, 200, 250, 0.12)' });
    const tintedRelease = checkCold && await publish(app, env,
      join(dir, 'duo-tinted-' + definition.viewport.join('x')), 'release');
    if (tintedRelease) assert.deepEqual(tintedRelease.refusals, []);
    const selection = rows['select-panes'] = await selectPanes(app, env, browser);
    const spacing = step('lab-spacing');
    const beforeSpacing = await frame(page);
    rows[spacing.id] = await unchangedRefusal(app, env,
      ['set-style', 'web', '--property', spacing.property, '--value', spacing.value], 'session.no-target');
    assert.match(rows[spacing.id].answer.findings[0].message, /binds `gap` to \(anchored \? 0 : 12\)/);
    assert.deepEqual(await frame(page), beforeSpacing);
    assert.deepEqual((await ok(app, env, 'show', 'web')).selection, selection.selection);
    assert.equal(await style(page, selection.owner.id, 'gap'), selection.owner.gap);

    // Measure the inverse where its reader is visible. This is the tint's edit id.
    assert.equal((await ok(app, env, 'open', 'web', arrangement)).url, arrangement);
    await page(twoFrames);
    const undoTint = await duoWrite(app, env, browser, timing, file, ['undo', 'web', '--expect', tinted.edit]);
    assert.equal(passed(undoTint).undid, tinted.edit);
    assert.deepEqual(snapshot(app, duoFiles), input);
    assert.deepEqual(await bothSchemes(browser, reader), bothBefore);
    undoTint.paint = explain.colors;
    assert.equal((await ok(app, env, 'open', 'web', panes)).url, panes);
    rows['undo-spacing'] = await unchangedRefusal(app, env, ['undo', 'web'], 'session.nothing-to-undo');
    assert.equal(await style(page, selection.owner.id, 'gap'), '12px');
    const operations = Bun.TOML.parse(fromRoot('cli/tables/operations.toml')).operation;
    const save = step('save-session').operation;
    assert(!operations.some(row => row.verb === save), 'the workload now has a changeset save verb');
    rows['save-session'] = await unchangedRefusal(app, env, [save], 'cli.unknown-verb');
    const reopen = step('reopen-session').operation;
    assert.equal(operations.find(row => row.verb === reopen).target.name, 'checkpoint');
    rows['reopen-session'] = await unchangedRefusal(app, env, [reopen, 'web'], 'cli.missing-argument');
    assert.deepEqual(snapshot(app, duoFiles), input);

    const cold = checkCold ? await coldChromium(definition, async cold => ({
      baseline: await compareColdRelease(cold, baseline.release, {
        [arrangement]: { paint: bothBefore, tab: rows['inspect-lab'].tab }, [panes]: selection.owner,
      }, reader),
      tint: await compareColdRelease(cold, tintedRelease, {
        [arrangement]: { paint: bothTinted, tab: rows['inspect-lab'].tab },
      }, reader),
    })) : null;
    return { browser: browser.browser, rows, undoTint, cold };
  });
}

if (import.meta.main) {
  const selectOnly = process.argv.includes('--select-only');
  const duoOnly = process.argv.includes('--duo-only');
  assert(!(selectOnly && duoOnly), 'choose one subset');
  const output = process.argv.slice(2).find(arg => !arg.startsWith('--'));
  assert(output, 'give a path outside the worktree for the reading JSON');
  const dir = realpathSync(mkdtempSync(join(tmpdir(), 'forma-web-')));
  const runs = [];
  const worst = {};
  try {
    const env = browserEnv(dir);
    const duoEnvironment = selectOnly ? null : bakeEnv(env);
    let baseline;
    if (!selectOnly) {
      const input = snapshot(duoApp, duoFiles);
      assert.deepEqual(input, duoReading.inputs);
      const release = await publish(duoApp, duoEnvironment, join(dir, 'duo-release'), 'release');
      const development = await publish(duoApp, duoEnvironment, join(dir, 'duo-development'), 'development');
      baseline = { input, release, development, steps: duoSteps };
      for (const [mode, publication] of Object.entries({ release, development })) {
        console.log(`Duo Lab ${mode}: ${publication.documents.length} documents, ${publication.refusals.length} refusals, ${publication.warnings.length} warnings`);
      }
      writeFileSync(output, JSON.stringify({ profiles, baseline, runs }, null, 2));
      for (const publication of [release, development]) {
        assert.deepEqual(publication.refusals, []);
        assert.equal(publication.verdict, 'pass');
        for (const route of duoSteps.map(step).flatMap(row => row.url ? [row.url] : [])) {
          assert(publication.documents.includes(route.slice(1) + '/index.html'), route);
        }
      }
    }
    const keepWorst = (id, ms, traceEvents) => {
      if (!worst[id] || ms > worst[id].ms) worst[id] = { ms, traceEvents };
    };
    for (const [name, definition] of Object.entries(profiles)) {
      for (let repeat = 1; repeat <= 5; repeat++) {
        if (selectOnly) {
          const sample = await inStarter(dir, env, definition, (app, browser) => measuredSelection(app, env, browser));
          runs.push({ profile: name, repeat, rows: { 'select-starter': sample } });
          console.log(name, repeat, 'select-starter', sample.ms.toFixed(2), 'ms');
          continue;
        }
        let starterRun;
        if (!duoOnly) {
          const { entries, ...reading } = await starter(dir, env, definition);
          starterRun = reading;
          const { ms } = reading.rows['typed-spacing'];
          keepWorst('typed-spacing', ms, entries);
          console.log(`${name} ${repeat}: typed spacing ${ms.toFixed(2)} ms`);
        }
        const duoRun = await duo(dir, duoEnvironment, definition, baseline, repeat === 1);
        for (const [id, sample] of Object.entries({ 'tint-pane': duoRun.rows['tint-pane'], 'undo-tint': duoRun.undoTint })) {
          const { ms, trace } = sample;
          keepWorst(id, ms, trace);
          delete sample.trace;
          console.log(`${name} ${repeat}: ${id} ${ms.toFixed(2)} ms`);
        }
        runs.push({ profile: name, repeat, ...starterRun, duo: duoRun });
        writeFileSync(output, JSON.stringify({ profiles, baseline, runs }, null, 2));
      }
    }
    writeFileSync(output, JSON.stringify({ profiles, baseline, runs }, null, 2));
    for (const [id, sample] of Object.entries(worst))
      writeFileSync(`${output}.${id}-trace.json`, JSON.stringify(sample));
  } catch (error) {
    if (error.traceEvents)
      writeFileSync(`${output}.failed-trace.json`, JSON.stringify({ traceEvents: error.traceEvents }));
    throw error;
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
